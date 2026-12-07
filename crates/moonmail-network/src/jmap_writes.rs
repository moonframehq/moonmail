use {
    crate::{
        WriteAccess,
        jmap::{Client, JmapError, Result, field},
        store::SyncStore,
    },
    serde_json::{Value, json},
};
pub(crate) fn pointer(id: &str) -> String {
    id.replace('~', "~0").replace('/', "~1")
}
fn check(reply: &Value, field: &str, id: &str) -> Result<()> {
    let ok = if field == "destroyed" {
        reply[field]
            .as_array()
            .is_some_and(|a| a.iter().any(|v| v == id))
    } else {
        reply[field].get(id).is_some()
    };
    if ok {
        Ok(())
    } else if reply["notUpdated"][id]["type"] == "notFound"
        || reply["notDestroyed"][id]["type"] == "notFound"
    {
        Err(JmapError::NotFound)
    } else if ["notUpdated", "notCreated", "notDestroyed"]
        .iter()
        .any(|f| reply[*f].get(id).is_some())
    {
        Err(JmapError::Rejected)
    } else {
        Err(JmapError::Protocol)
    }
}
impl Client {
    pub fn keyword(
        &self,
        access: &WriteAccess,
        id: &str,
        keyword: &str,
        enabled: bool,
    ) -> Result<()> {
        self.patch(
            access,
            "Email/set",
            id,
            json!({format!("keywords/{}",pointer(keyword)):enabled.then_some(true)}),
        )
    }
    pub fn transfer(
        &self,
        access: &WriteAccess,
        id: &str,
        source: Option<&str>,
        destination: &str,
    ) -> Result<()> {
        let mut patch = json!({format!("mailboxIds/{}",pointer(destination)):true});
        if let Some(source) = source.filter(|s| *s != destination) {
            patch[format!("mailboxIds/{}", pointer(source))] = Value::Null;
        }
        self.patch(access, "Email/set", id, patch)
    }
    fn patch(&self, access: &WriteAccess, method: &str, id: &str, patch: Value) -> Result<()> {
        check(
            &self.change(access, method, json!({"update":{id:patch}}))?,
            "updated",
            id,
        )
    }
    pub fn destroy_email(&self, access: &WriteAccess, id: &str) -> Result<()> {
        check(
            &self.change(access, "Email/set", json!({"destroy":[id]}))?,
            "destroyed",
            id,
        )
    }
    pub fn create_mailbox(
        &self,
        access: &WriteAccess,
        name: &str,
        parent: Option<&str>,
    ) -> Result<String> {
        let result = self.change(
            access,
            "Mailbox/set",
            json!({"create":{"new":{"name":name,"parentId":parent}}}),
        )?;
        check(&result, "created", "new")?;
        Ok(field(&result["created"]["new"], "id")?.into())
    }
    pub fn rename_mailbox(
        &self,
        access: &WriteAccess,
        id: &str,
        name: &str,
        parent: Option<&str>,
    ) -> Result<()> {
        self.patch(
            access,
            "Mailbox/set",
            id,
            json!({"name":name,"parentId":parent}),
        )
    }
    pub fn delete_mailbox(&self, access: &WriteAccess, id: &str) -> Result<()> {
        check(
            &self.change(access, "Mailbox/set", json!({"destroy":[id]}))?,
            "destroyed",
            id,
        )
    }
}

impl Client {
    fn flush_flags(
        &self,
        access: &WriteAccess,
        account: &str,
        store: &mut SyncStore<'_>,
        boundary: &impl Fn() -> crate::Result<()>,
    ) -> crate::Result<()> {
        let mut after = 0;
        loop {
            let flags = store.reader().jmap_flags(account, after, self.set_batch)?;
            let Some(last) = flags.last() else {
                return Ok(());
            };
            after = last.id;
            boundary()?;
            let mut updates = serde_json::Map::new();
            for flag in &flags {
                let patch = updates.entry(&flag.remote).or_insert_with(|| json!({}));
                patch[format!("keywords/${}", flag.kind)] = json!(flag.value.then_some(true));
            }
            let reply = self.change(access, "Email/set", json!({"update":updates}))?;
            let mut accepted = Vec::new();
            let mut failure = None;
            for flag in flags {
                match check(&reply, "updated", &flag.remote) {
                    Ok(()) | Err(JmapError::NotFound) => accepted.push(flag),
                    Err(error) => {
                        failure.get_or_insert(error);
                    },
                }
            }
            store.write_low("acknowledge_jmap_flags", move |archive| {
                let refs: Vec<&_> = accepted.iter().collect();
                archive.acknowledge_jmap_flags(&refs)
            })?;
            if let Some(error) = failure {
                return Err(error.into());
            }
        }
    }

    pub(crate) fn flush_edits(
        &self,
        access: &WriteAccess,
        account: &str,
        store: &mut SyncStore<'_>,
        stop: &impl Fn() -> bool,
    ) -> crate::Result<()> {
        let boundary = || {
            if stop() {
                Err(crate::Error::Cancelled)
            } else {
                Ok(())
            }
        };
        self.flush_flags(access, account, store, &boundary)?;
        let mut after = 0;
        loop {
            let ops = store.reader().keyword_operations(account, after)?;
            if ops.is_empty() {
                break;
            }
            for op in ops {
                after = op.id;
                if op.state != "queued" || op.epoch != 0 {
                    continue;
                }
                boundary()?;
                let op_id = op.id;
                if !store.reader().keyword_source_exists(op_id)? {
                    store.write_low("block_keyword", move |archive| {
                        archive.block_keyword(op_id, "Source membership disappeared")
                    })?;
                    continue;
                }
                let result = self.keyword(
                    access,
                    &store.reader().jmap_remote(account, op.uid)?,
                    &op.keyword,
                    op.value,
                );
                match result {
                    Ok(()) => {
                        store.write_low("acknowledge_keyword", move |archive| {
                            archive.acknowledge_keyword(op_id)
                        })?;
                    },
                    Err(JmapError::Rejected) => {
                        store.write_low("reject_keyword", move |archive| {
                            archive.reject_keyword(
                                op_id,
                                "The JMAP server rejected the keyword change",
                            )
                        })?;
                    },
                    Err(JmapError::NotFound) => {
                        store.write_low("block_keyword", move |archive| {
                            archive
                                .block_keyword(op_id, "The JMAP server rejected the keyword change")
                        })?;
                    },
                    Err(e) => return Err(e.into()),
                }
            }
        }
        let folders = store.reader().jmap_folder_map(account)?;
        for op in store.reader().pending_moves(account)? {
            boundary()?;
            if op.epoch != 0 {
                continue;
            }
            let op_id = op.id;
            let find = |id| {
                folders
                    .iter()
                    .find(|(_, local, _)| *local == id)
                    .map(|(remote, _, _)| remote)
            };
            let (Some(source), Some(dest)) = (find(op.source_id), find(op.destination_id)) else {
                store.write_low("fail_queued_move", move |archive| {
                    archive.fail_queued_move(op_id, "Mailbox disappeared")
                })?;
                continue;
            };
            let email = store.reader().jmap_remote(account, op.uid)?;
            let data = self.method(
                "Email/get",
                json!({"ids":[email],"properties":["mailboxIds"]}),
            )?;
            let list = data["list"].as_array().ok_or(JmapError::Protocol)?;
            if !list.is_empty() && (list.len() != 1 || list[0]["id"] != email) {
                return Err(JmapError::Protocol.into());
            }
            if list
                .first()
                .is_none_or(|row| row["mailboxIds"][source] != true)
            {
                store.write_low("fail_queued_move", move |archive| {
                    archive.fail_queued_move(op_id, "Source membership disappeared")
                })?;
                continue;
            }
            let mut patch = json!({format!("mailboxIds/{}",pointer(dest)):true});
            if op.kind == "move" && source != dest {
                patch[format!("mailboxIds/{}", pointer(source))] = Value::Null;
            }
            let args = json!({"ifInState":field(&data,"state")?,"update":{&email:patch}});
            if store.write_low("claim_move", move |archive| archive.claim_move(op_id))? {
                let outcome = self
                    .change(access, "Email/set", args)
                    .and_then(|reply| check(&reply, "updated", &email));
                let (state, detail) = operation_result(&outcome);
                store.write_low("finish_move", move |archive| {
                    archive.finish_move(op_id, state, detail)
                })?;
                outcome?;
            }
        }
        if let Some(op) = store.reader().pending_folder_edit(account)? {
            boundary()?;
            // Refresh Mailbox state right before Mailbox/set so unrelated
            // email arrivals since the last sync do not trigger stateMismatch.
            self.refresh_folders(store, account)?;
            let folders = store.reader().jmap_folder_map(account)?;
            let (state, _) = store.reader().jmap_states(account)?;
            let by_path = |path: &str| {
                folders
                    .iter()
                    .find(|(_, _, p)| p == path)
                    .map(|(remote, _, _)| remote.as_str())
            };
            let parts = |path: &str| -> Result<Value> {
                let (parent, name) = match path.rsplit_once('/') {
                    Some((prefix, name)) => {
                        (Some(by_path(prefix).ok_or(JmapError::Rejected)?), name)
                    },
                    None => (None, path),
                };
                Ok(json!({"name":name.replace("%2F","/").replace("%25","%"),"parentId":parent}))
            };
            let op_id = op.id;
            if op.members.iter().any(|m| {
                m.epoch != 0 || !folders.iter().any(|(_, id, p)| *id == m.id && *p == m.name)
            }) {
                store.write_low("fail_folder_edit", move |archive| {
                    archive.fail_folder_edit(op_id, "Folder changed since queuing")
                })?;
                return Ok(());
            }
            use moonmail_core::FolderChange;
            let (mut args, key, id) = match &op.change {
                FolderChange::Create { name } => {
                    (json!({"create":{"new":parts(name)?}}), "created", "new")
                },
                FolderChange::Rename {
                    source,
                    destination,
                } => {
                    let id = by_path(source).ok_or(JmapError::Rejected)?;
                    (json!({"update":{id:parts(destination)?}}), "updated", id)
                },
                FolderChange::Delete { name } => {
                    let id = by_path(name).ok_or(JmapError::Rejected)?;
                    (
                        json!({"destroy":[id],"onDestroyRemoveEmails":true}),
                        "destroyed",
                        id,
                    )
                },
            };
            args["ifInState"] = json!(state);
            if store.write_low("claim_folder_edit", move |archive| {
                archive.claim_folder_edit(op_id)
            })? {
                let outcome = self
                    .change(access, "Mailbox/set", args)
                    .and_then(|reply| check(&reply, key, id));
                let (state, detail) = operation_result(&outcome);
                store.write_low("finish_folder_edit", move |archive| {
                    archive.finish_folder_edit(&op, state, detail)
                })?;
                outcome?;
            }
        }
        Ok(())
    }
}
fn operation_result(result: &Result<()>) -> (&'static str, &'static str) {
    match result {
        Ok(()) => ("done", "The JMAP server acknowledged the change"),
        Err(
            JmapError::Rejected
            | JmapError::NotFound
            | JmapError::Unauthorized
            | JmapError::StateMismatch,
        ) => ("failed", "The JMAP server rejected the change"),
        Err(_) => (
            "unknown",
            "JMAP response was interrupted; inspect the folder before retrying",
        ),
    }
}
