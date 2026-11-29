//! The account's name in From and the sending domain in Message-ID.
use {
    mailparse::MailHeaderMap,
    moonmail_network::{Account, Provider, prepare_message},
    moonmail_store::{Draft, Identity},
};
type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

fn draft(identity: Option<Identity>) -> Draft {
    Draft {
        id: "draft".into(),
        account: "alice@stal.test".into(),
        identity,
        recipients: "bob@stal.test".into(),
        subject: "Synthetic".into(),
        body: "Synthetic body".into(),
        ..Default::default()
    }
}

fn headers(account: &Account, draft: &Draft) -> Result<(String, String)> {
    let (raw, _) = prepare_message(account, draft)?;
    let parsed = mailparse::parse_mail(&raw)?;
    Ok((
        parsed.headers.get_first_value("From").ok_or("no From")?,
        parsed
            .headers
            .get_first_value("Message-ID")
            .ok_or("no Message-ID")?,
    ))
}

#[test]
fn from_carries_the_account_name_and_message_id_the_sending_domain() -> Result {
    let mut account = Account::preset(Provider::Other, "alice@stal.test")?;
    let (from, id) = headers(&account, &draft(None))?;
    assert_eq!(from, "<alice@stal.test>");
    assert!(id.ends_with("@stal.test>"), "{id}");

    account.name = "Alice Example".into();
    let (from, first) = headers(&account, &draft(None))?;
    assert_eq!(from, "\"Alice Example\" <alice@stal.test>");
    let (_, second) = headers(&account, &draft(None))?;
    assert_ne!(first, second, "Message-IDs never repeat");

    // An unnamed identity for the account's address takes the account's name;
    // an alias keeps its own (empty) name and its own domain.
    let own = Identity {
        id: "own".into(),
        account: account.email.clone(),
        address: account.email.clone(),
        ..Default::default()
    };
    assert_eq!(
        headers(&account, &draft(Some(own)))?.0,
        "\"Alice Example\" <alice@stal.test>"
    );
    let alias = Identity {
        id: "alias".into(),
        account: account.email.clone(),
        address: "alice@alias.test".into(),
        ..Default::default()
    };
    let (from, id) = headers(&account, &draft(Some(alias)))?;
    assert_eq!(from, "<alice@alias.test>");
    assert!(id.ends_with("@alias.test>"), "{id}");
    Ok(())
}
