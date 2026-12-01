const icons = {
  mails: "M4 6h14v10H4z M4 7l7 5 7-5 M8 18h12V9",
  calendar: "M4 5h16v15H4z M16 3v4 M8 3v4 M4 10h16",
  users: "M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2 M9 7a4 4 0 1 0 0 8 4 4 0 0 0 0-8 M22 21v-2a4 4 0 0 0-3-3.87 M16 3.13a4 4 0 0 1 0 7.75",
  listChecks: "M3 7l2 2 4-4 M3 15l2 2 4-4 M13 7h8 M13 15h8",
  settings: "M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8 M12 2v2 M12 20v2 M4.93 4.93l1.41 1.41 M17.66 17.66l1.41 1.41 M2 12h2 M20 12h2 M4.93 19.07l1.41-1.41 M17.66 6.34l1.41-1.41",
  fileText: "M6 2h9l5 5v15H6z M14 2v6h6 M9 13h6 M9 17h4",
  send: "m22 2-7 20-4-9L2 9z M11 13 22 2",
  search: "M16 10a6 6 0 1 1-12 0 6 6 0 0 1 12 0 m-2 4 6 6",
  sidebar: "M3 3h18v18H3z M9 3v18",
  inbox: "M5 3h14l3 12v6H2v-6z M2 15h6l2 3h4l2-3h6",
  archive: "M3 3h18v5H3z M5 8v13h14V8 M9 12h6",
  ban: "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0 M6 6l12 12",
  trash: "M4 6h16 M9 6V3h6v3 M6 6l1 15h10l1-15 M10 10v7 M14 10v7",
  mail: "M3 5h18v14H3z m0 1 9 7 9-7",
  flag: "M5 22V3 M5 4c5-5 9 5 15 0v11c-6 5-10-5-15 0",
  list: "M8 6h13 M8 12h13 M8 18h13 M3 6h.01 M3 12h.01 M3 18h.01",
  folderOpen: "M2 7h7l2 3h11v9H2z",
  at: "M16 12a4 4 0 1 1-8 0 4 4 0 0 1 8 0zm0 0v1.5a2.5 2.5 0 0 0 5 0V12a9 9 0 1 0-4.5 7.8",
  sync: "M20 8a8 8 0 0 0-14-3L3 8 M3 3v5h5 M4 16a8 8 0 0 0 14 3l3-3 M21 21v-5h-5",
  move: "M5 12h14 M13 6l6 6-6 6",
  copy: "M8 8h12v12H8z M4 16V4h12",
  tag: "M20.59 13.41l-7.17 7.17a2 2 0 0 1-2.83 0L2 12V2h10l8.59 8.59a2 2 0 0 1 0 2.82z M7 7h.01",
  upload: "M12 16V4 M7 9l5-5 5 5 M4 20h16",
  folder: "M3 6h7l2 3h9v10H3z",
  bot: "M12 2v3 M5 8h14v11H5z M9 13h.01 M15 13h.01 M9 17h6",
  chevDown: "m6 9 6 6 6-6",
  chevUp: "m6 15 6-6 6 6",
  alert: "M12 9v4 M12 17h.01 M10.29 3.86 1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z",
  check: "m5 13 4 4L19 7",
};

const icon = (name, cls = "") =>
  `<svg class="icon ${cls}" viewBox="0 0 24 24" aria-hidden="true"><path d="${icons[name] || icons.listChecks}"/></svg>`;

const INITIAL_OPERATIONS = [
  {
    id: 101,
    kind: "move",
    kindLabel: "Move",
    icon: "move",
    subject: "Notes from the coast",
    from: "INBOX",
    to: "Trash",
    account: "you@example.com",
    uid: 4812,
    epoch: 1709312,
    state: "failed",
    statusLabel: "Failed",
    detail: "Destination folder disappeared; choose an active folder or cancel this move.",
    guidance: "The message is still safely in INBOX. Cancel this queued move to clear it.",
    time: "12:04",
  },
  {
    id: 102,
    kind: "move",
    kindLabel: "Move",
    icon: "move",
    subject: "Re: A quieter place to work",
    from: "INBOX",
    to: "Trash",
    account: "you@example.com",
    uid: 4819,
    epoch: 1709312,
    state: "unknown",
    statusLabel: "Uncertain",
    detail: "Connection dropped after IMAP MOVE was sent; outcome was not confirmed.",
    guidance: "Uncertain moves are never automatically repeated. Run Sync and check both INBOX and Trash before dismissing.",
    time: "12:01",
  },
  {
    id: 103,
    kind: "delete",
    kindLabel: "Delete",
    icon: "trash",
    subject: "Old newsletter digest (UID 4703)",
    from: "Trash",
    to: "",
    account: "you@example.com",
    uid: 4703,
    epoch: 1709310,
    state: "stale",
    statusLabel: "Stale UID",
    detail: "Server UIDVALIDITY changed before UID EXPUNGE ran.",
    guidance: "Moonmail refused to expunge a different UID epoch. Dismiss this stale record.",
    time: "11:54",
  },
  {
    id: 104,
    kind: "draft_upload",
    kindLabel: "Draft upload",
    icon: "upload",
    subject: "Quarterly studio notes",
    from: "Drafts",
    to: "",
    account: "studio@example.org",
    uid: 0,
    epoch: 0,
    state: "unknown",
    statusLabel: "Uncertain",
    detail: "APPEND response timed out; a copy may already exist in Drafts on the server.",
    guidance: "Check Drafts on the server to avoid creating a duplicate before retrying upload.",
    time: "11:48",
  },
  {
    id: 105,
    kind: "keyword",
    kindLabel: "Tag +",
    icon: "tag",
    subject: "+project-alpha · Re: Studio visit",
    from: "INBOX",
    to: "",
    account: "studio@example.org",
    uid: 9104,
    epoch: 88210,
    state: "blocked",
    statusLabel: "Blocked",
    detail: "Server returned NO for custom IMAP keyword $project-alpha in this mailbox.",
    guidance: "Retry after checking server keyword support, or discard local intent to match server flags.",
    time: "11:45",
  },
  {
    id: 106,
    kind: "move",
    kindLabel: "Move",
    icon: "move",
    subject: "A quieter place to work",
    from: "INBOX",
    to: "Archive",
    account: "you@example.com",
    uid: 4820,
    epoch: 1709312,
    state: "queued",
    statusLabel: "Queued",
    detail: "Waiting for next Sync.",
    guidance: "Queued moves survive app restart and upload on the next Sync (up to 100 per run).",
    time: "12:08",
  },
  {
    id: 107,
    kind: "folder_rename",
    kindLabel: "Folder rename",
    icon: "folder",
    subject: "Projects/2025",
    from: "Projects/2025",
    to: "Projects/Archive-2025",
    account: "studio@example.org",
    uid: 0,
    epoch: 0,
    state: "queued",
    statusLabel: "Queued",
    detail: "Waiting for next Sync.",
    guidance: "Renames the folder and its 3 child mailboxes on the server during Sync.",
    time: "12:06",
  },
  {
    id: 108,
    kind: "copy",
    kindLabel: "Copy",
    icon: "copy",
    subject: "Photographs from Lisbon",
    from: "INBOX",
    to: "Personal/Reading",
    account: "you@example.com",
    uid: 4802,
    epoch: 1709312,
    state: "queued",
    statusLabel: "Queued",
    detail: "Waiting for next Sync.",
    guidance: "Copies keep the original message in INBOX after server acknowledgment.",
    time: "12:05",
  },
  {
    id: 109,
    kind: "move",
    kindLabel: "Move",
    icon: "move",
    subject: "Dinner at seven?",
    from: "INBOX",
    to: "Archive",
    account: "you@example.com",
    uid: 4788,
    epoch: 1709312,
    state: "done",
    statusLabel: "Done",
    detail: "Acknowledged by server at 11:32 UTC.",
    guidance: "Completed cleanly. Kept briefly in recent history for auditability.",
    time: "11:32",
  },
  {
    id: 110,
    kind: "folder_create",
    kindLabel: "Folder create",
    icon: "folder",
    subject: "Invoices/2026",
    from: "Invoices/2026",
    to: "",
    account: "studio@example.org",
    uid: 0,
    epoch: 0,
    state: "done",
    statusLabel: "Done",
    detail: "Created on server at 11:18 UTC.",
    guidance: "Folder is active and subscribed.",
    time: "11:18",
  },
];

const SEVERITY = {
  failed: 0,
  unknown: 1,
  stale: 2,
  blocked: 3,
  queued: 4,
  running: 5,
  done: 6,
};

let operations = structuredClone(INITIAL_OPERATIONS);
let view = "split-right";
let filter = "all"; // all | attention | queued | done
let searchQuery = "";
let sortKey = "severity";
let sortAsc = true;
let selectedId = 101;
let checkedIds = new Set();
let pendingConfirmId = null;

const canvas = document.getElementById("canvas");
const stage = document.querySelector(".stage");

const NOTES = {
  "split-right": [
    "01 / TABLE + RIGHT INSPECTOR",
    "Full action table, inspector on the right.",
    "Every operation stays a single scannable row with full mail-table columns (action, subject, route, account, status, time) and a full-height right inspector pane for failure details and safe recovery actions.",
  ],
  "full-table": [
    "02 / FULL TABLE + INLINE ACTIONS",
    "Maximum rows, zero split chrome.",
    "Mirrors Moonmail's People and Mailing Lists screens: a full-height dense table with one-click Cancel/Retry buttons right on the row, and a slim top confirmation bar when an uncertain operation needs explicit sign-off.",
  ],
  "split-bottom": [
    "03 / TABLE + BOTTOM INSPECTOR",
    "Classic horizontal split.",
    "Same full-column monospace action table on top with the inspection and recovery pane below, matching MailMate's horizontal message-list + preview layout.",
  ],
};

function esc(value) {
  return String(value ?? "").replace(
    /[&<>"']/g,
    (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c],
  );
}

function isAttention(op) {
  return ["failed", "unknown", "stale", "blocked"].includes(op.state);
}

function isUnresolved(op) {
  return op.state !== "done";
}

function isBulkCancelable(op) {
  return (
    (op.kind === "move" || op.kind === "copy" || op.kind.startsWith("folder_")) &&
    (op.state === "queued" || op.state === "failed")
  );
}

function routeText(op) {
  if (op.to) {
    return `${esc(op.from)}<span class="route-arrow">→</span>${esc(op.to)}`;
  }
  const uidPart = op.uid ? ` · UID ${op.uid}` : "";
  return `${esc(op.from)}${uidPart}`;
}

function filteredOps() {
  const q = searchQuery.trim().toLowerCase();
  let list = operations.filter((op) => {
    if (filter === "attention" && !isAttention(op)) return false;
    if (filter === "queued" && op.state !== "queued") return false;
    if (filter === "done" && op.state !== "done") return false;
    if (q) {
      const hay = `${op.kindLabel} ${op.subject} ${op.from} ${op.to} ${op.account} ${op.statusLabel} ${op.detail}`.toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });

  list.sort((a, b) => {
    let cmp = 0;
    if (sortKey === "severity") {
      cmp = (SEVERITY[a.state] ?? 9) - (SEVERITY[b.state] ?? 9) || a.id - b.id;
    } else if (sortKey === "kind") {
      cmp = a.kindLabel.localeCompare(b.kindLabel) || a.id - b.id;
    } else if (sortKey === "subject") {
      cmp = a.subject.localeCompare(b.subject);
    } else if (sortKey === "account") {
      cmp = a.account.localeCompare(b.account) || a.id - b.id;
    } else if (sortKey === "time") {
      cmp = b.time.localeCompare(a.time);
    }
    return sortAsc ? cmp : -cmp;
  });

  return list;
}

function renderMiniRails() {
  const before = document.getElementById("mini-rail-before");
  const after = document.getElementById("mini-rail-after");
  if (!before || !after) return;
  before.innerHTML = `
    <span class="m-icon" title="Mail">${icon("mails", "tiny")}</span>
    <span class="m-icon" title="Calendars">${icon("calendar", "tiny")}</span>
    <span class="m-icon removed" title="Drafts (removed)">${icon("fileText", "tiny")}</span>
    <span class="m-icon removed" title="Outbox (removed)">${icon("send", "tiny")}</span>
    <span class="m-icon removed" title="Saved Searches (removed)">${icon("search", "tiny")}</span>
    <span class="m-icon active" title="Mail Operations">${icon("listChecks", "tiny")}</span>
    <span class="m-spacer"></span>
    <span class="m-icon moved" title="Contacts / People (was at bottom)">${icon("users", "tiny")}</span>
    <span class="m-icon" title="Settings">${icon("settings", "tiny")}</span>
  `;
  after.innerHTML = `
    <span class="m-icon" title="Mail">${icon("mails", "tiny")}</span>
    <span class="m-icon" title="Calendars">${icon("calendar", "tiny")}</span>
    <span class="m-icon moved" title="Contacts / People (moved up)">${icon("users", "tiny")}</span>
    <span class="m-icon active" title="Mail Operations">${icon("listChecks", "tiny")}</span>
    <span class="m-spacer"></span>
    <span class="m-icon" title="Settings">${icon("settings", "tiny")}</span>
  `;
}

function activityBarHTML(unresolvedCount, attentionCount) {
  return `
    <nav class="activity-bar" aria-label="Activity bar">
      <button class="activity-btn" title="Mail" data-demo="Mail">
        ${icon("mails", "rail")}
        <span class="activity-badge">17</span>
      </button>
      <button class="activity-btn" title="Calendars" data-demo="Calendars">
        ${icon("calendar", "rail")}
      </button>
      <button class="activity-btn moved-highlight" title="Contacts (moved up from bottom)" data-demo="Contacts · moved up in activity bar">
        ${icon("users", "rail")}
      </button>
      <button class="activity-btn selected" title="Mail operations" data-demo="Mail operations">
        ${icon("listChecks", "rail")}
        ${unresolvedCount > 0 ? `<span class="activity-badge ${attentionCount > 0 ? "warn" : ""}">${unresolvedCount}</span>` : ""}
      </button>
      <div class="activity-spacer"></div>
      <button class="activity-btn" title="Settings · ⌘," data-demo="Settings">
        ${icon("settings", "rail")}
      </button>
    </nav>
  `;
}

function sidebarHTML(unresolvedCount) {
  const row = (ic, label, count = "", extra = "", iconCls = "") =>
    `<button class="side-row ${extra}" data-demo="${label}">${icon(ic, iconCls)}<span>${label}</span>${count !== "" ? `<span class="side-count ${extra.includes("selected") && count ? "pill" : ""}">${count}</span>` : ""}</button>`;

  return `
    <aside class="sidebar" aria-label="Mailboxes">
      <div class="sidebar-label">Favorites</div>
      ${row("mails", "All Messages", "17", "", "blue")}
      ${row("inbox", "Inbox", "11", "", "blue")}
      ${row("archive", "Archive")}
      ${row("send", "Sent", "6")}
      ${row("ban", "Junk")}
      ${row("trash", "Trash")}

      <div class="sidebar-label">Views</div>
      ${row("mail", "Unread", "", "", "blue")}
      ${row("flag", "Flagged", "", "", "amber")}
      ${row("list", "Mailing Lists")}
      ${row("listChecks", "Mail Operations", unresolvedCount > 0 ? String(unresolvedCount) : "", "selected", "blue")}
      ${row("folderOpen", "Move & Folders")}

      <div class="sidebar-label">Accounts</div>
      ${row("at", "you@example.com", "11")}
      ${row("folder", "Personal", "", "indent")}
      ${row("folder", "Projects", "", "indent")}
      ${row("at", "studio@example.org", "6")}
    </aside>
  `;
}

function toolbarHTML(unresolvedCount, attentionCount, queuedCount, doneCount) {
  const seg = (id, label, count) =>
    `<button class="${filter === id ? "active" : ""}" data-filter="${id}">${label} <span class="seg-count">${count}</span></button>`;

  return `
    <header class="toolbar">
      <div class="toolbar-title-group">
        <span class="toolbar-title">Mail Operations</span>
        <span class="toolbar-sub">${unresolvedCount} unresolved · ${attentionCount} need attention · ${queuedCount} queued</span>
      </div>
      <div class="segmented" role="tablist" aria-label="Filter operations">
        ${seg("all", "All", operations.length)}
        ${seg("attention", "Needs attention", attentionCount)}
        ${seg("queued", "Queued", queuedCount)}
        ${seg("done", "Done", doneCount)}
      </div>
      <span class="spacer"></span>
      <button class="tool-btn primary" data-action="sync" ${queuedCount === 0 ? "disabled" : ""}>
        ${icon("sync", "tiny")} Sync now${queuedCount > 0 ? ` (${queuedCount})` : ""}
      </button>
      <label class="search-box">
        ${icon("search", "tiny")}
        <input id="op-search" type="search" placeholder="Filter operations…" value="${esc(searchQuery)}" aria-label="Filter operations" />
      </label>
      <button class="circle-btn" title="Assistant · ⌘J" data-demo="Assistant">
        ${icon("bot")}
      </button>
    </header>
  `;
}

function inlineActionButtons(op) {
  if (op.state === "done") {
    return `<span class="muted-cell" style="font-family:var(--body-font);font-size:11px;">${op.time}</span>`;
  }
  if (op.state === "queued") {
    return `<button class="row-action-btn" data-op-action="cancel" data-op-id="${op.id}">Cancel</button>`;
  }
  if (op.state === "failed") {
    return `<button class="row-action-btn danger" data-op-action="cancel" data-op-id="${op.id}">Cancel</button>`;
  }
  if (op.state === "unknown" && op.kind === "draft_upload") {
    return `<button class="row-action-btn warn" data-op-action="confirm-retry" data-op-id="${op.id}">Retry…</button>`;
  }
  if (op.state === "unknown") {
    return `<button class="row-action-btn warn" data-op-action="confirm-dismiss" data-op-id="${op.id}">Dismiss…</button>`;
  }
  if (op.state === "stale") {
    return `<button class="row-action-btn warn" data-op-action="dismiss" data-op-id="${op.id}">Dismiss</button>`;
  }
  if (op.state === "blocked") {
    return `
      <button class="row-action-btn" data-op-action="retry" data-op-id="${op.id}">Retry</button>
      <button class="row-action-btn danger" data-op-action="discard" data-op-id="${op.id}">Discard</button>
    `;
  }
  return "";
}

function sortChevron(key) {
  if (sortKey !== key) return "";
  return icon(sortAsc ? "chevDown" : "chevUp", "tiny");
}

function tableHTML(list) {
  const showInline = view === "full-table";
  const allCancelable = list.filter(isBulkCancelable);
  const allChecked =
    allCancelable.length > 0 && allCancelable.every((o) => checkedIds.has(o.id));

  const headerCells = `
    <th class="col-check"><button data-action="toggle-all" title="Select cancelable rows">${allChecked ? "☑" : "□"}</button></th>
    <th class="col-dot" title="Status">●</th>
    <th class="col-action"><button data-sort="kind">Action ${sortChevron("kind")}</button></th>
    <th><button data-sort="subject">Subject / Item ${sortChevron("subject")}</button></th>
    <th class="col-route">Folder / Route</th>
    <th class="col-account"><button data-sort="account">Account ${sortChevron("account")}</button></th>
    <th class="col-status"><button data-sort="severity">Status ${sortChevron("severity")}</button></th>
    ${showInline ? `<th class="col-inline-btn">Recovery</th>` : `<th class="col-time"><button data-sort="time">Time ${sortChevron("time")}</button></th>`}
  `;

  const bodyRows =
    list.length === 0
      ? ""
      : list
          .map((op) => {
            const isSel = op.id === selectedId;
            const checked = checkedIds.has(op.id);
            const canCheck = isBulkCancelable(op);
            const checkCell = canCheck
              ? `<button class="check-glyph ${checked ? "checked" : ""}" data-check="${op.id}" aria-label="Select operation">${checked ? "☑" : "□"}</button>`
              : `<span class="check-glyph" style="opacity:0.25">·</span>`;

            return `
              <tr class="${isSel ? "selected" : ""}" data-row="${op.id}" tabindex="0">
                <td class="col-check">${checkCell}</td>
                <td class="col-dot"><span class="state-dot ${op.state}" title="${op.statusLabel}"></span></td>
                <td class="col-action"><span class="kind-cell">${icon(op.icon, "tiny")}<span>${esc(op.kindLabel)}</span></span></td>
                <td title="${esc(op.subject)}">${esc(op.subject)}</td>
                <td class="col-route muted-cell" title="${esc(op.from)}${op.to ? " → " + esc(op.to) : ""}">${routeText(op)}</td>
                <td class="col-account muted-cell">${esc(op.account)}</td>
                <td class="col-status"><span class="status-pill ${op.state}">${esc(op.statusLabel)}</span></td>
                ${
                  showInline
                    ? `<td class="col-inline-btn"><span class="inline-action-group">${inlineActionButtons(op)}</span></td>`
                    : `<td class="col-time muted-cell">${esc(op.time)}</td>`
                }
              </tr>
            `;
          })
          .join("");

  const emptyHTML =
    list.length === 0
      ? `<div class="empty-state">${icon("check")}<div>No matching operations</div><small>Queued moves, folder edits, tag changes, and deletes appear here.</small></div>`
      : "";

  const confirmOp =
    showInline && pendingConfirmId
      ? operations.find((o) => o.id === pendingConfirmId)
      : null;

  const confirmBanner = confirmOp
    ? `
      <div class="confirm-banner">
        ${icon("alert", "tiny")}
        <div>
          <b>Confirm before ${confirmOp.kind === "draft_upload" ? "retrying" : "dismissing"}:</b>
          “${esc(confirmOp.subject)}” — ${esc(confirmOp.guidance)}
        </div>
        <span class="spacer"></span>
        ${
          confirmOp.kind === "draft_upload"
            ? `<button class="tool-btn warn small" data-op-action="retry" data-op-id="${confirmOp.id}">I checked Drafts — retry</button>`
            : `<button class="tool-btn warn small" data-op-action="dismiss" data-op-id="${confirmOp.id}">I checked both folders — dismiss</button>`
        }
        <button class="tool-btn small" data-action="close-confirm">Cancel</button>
      </div>
    `
    : "";

  const bulkBanner =
    checkedIds.size > 0
      ? `
      <div class="bulk-banner">
        <span><b>${checkedIds.size}</b> queued/failed operation${checkedIds.size === 1 ? "" : "s"} checked</span>
        <span class="spacer"></span>
        <button class="tool-btn danger small" data-action="bulk-cancel">Cancel selected (${checkedIds.size})</button>
        <button class="tool-btn small" data-action="clear-checked">Clear selection</button>
      </div>
    `
      : "";

  return `
    <div class="table-pane">
      ${bulkBanner}
      ${confirmBanner}
      <div class="table-scroll">
        <table class="ops-table" aria-label="Mail operations">
          <thead><tr>${headerCells}</tr></thead>
          <tbody>${bodyRows}</tbody>
        </table>
        ${emptyHTML}
      </div>
      <div class="table-footer">
        <span>${list.length} operation${list.length === 1 ? "" : "s"} shown · unresolved first · up to 100 per sync run</span>
        <span class="spacer"></span>
        <span>Queued changes survive restart</span>
      </div>
    </div>
  `;
}

function inspectorActionsHTML(op) {
  if (op.state === "done") {
    return `<span style="color:var(--ok);font-size:12px;">Completed cleanly — no action required.</span>`;
  }
  const btns = [];
  if (op.state === "queued") {
    btns.push(`<button class="tool-btn primary" data-action="sync">${icon("sync", "tiny")} Run Sync now</button>`);
    btns.push(`<button class="tool-btn" data-op-action="cancel" data-op-id="${op.id}">Cancel operation</button>`);
  } else if (op.state === "failed") {
    btns.push(`<button class="tool-btn danger" data-op-action="cancel" data-op-id="${op.id}">Cancel failed operation</button>`);
  } else if (op.state === "unknown" && op.kind === "draft_upload") {
    btns.push(`<button class="tool-btn warn" data-op-action="retry" data-op-id="${op.id}">I checked Drafts for this copy — retry</button>`);
  } else if (op.state === "unknown") {
    btns.push(`<button class="tool-btn warn" data-op-action="dismiss" data-op-id="${op.id}">I checked both folders — dismiss</button>`);
  } else if (op.state === "stale") {
    btns.push(`<button class="tool-btn warn" data-op-action="dismiss" data-op-id="${op.id}">Dismiss changed UIDVALIDITY</button>`);
  } else if (op.state === "blocked") {
    btns.push(`<button class="tool-btn primary" data-op-action="retry" data-op-id="${op.id}">Retry keyword edit</button>`);
    btns.push(`<button class="tool-btn danger" data-op-action="discard" data-op-id="${op.id}">Discard local intent</button>`);
  }
  if (op.kind === "move" || op.kind === "copy" || op.kind === "keyword") {
    btns.push(`<button class="tool-btn" data-demo="Jump to message in Mail">Show message</button>`);
  }
  return btns.join("");
}

function inspectorHTML(list) {
  const op = list.find((o) => o.id === selectedId) || list[0];
  if (!op) {
    return `<section class="inspector"><div class="empty-state">Select an operation to inspect details and recovery actions.</div></section>`;
  }
  selectedId = op.id;

  return `
    <section class="inspector" aria-label="Operation details">
      <div class="inspector-head">
        <span class="lbl">Action:</span>
        <span class="val"><b>${esc(op.kindLabel)}</b> · <span class="status-pill ${op.state}">${esc(op.statusLabel)}</span></span>
        <span class="lbl">Target:</span>
        <span class="val">${esc(op.subject)}</span>
        <span class="lbl">Route:</span>
        <span class="val mono">${routeText(op)}</span>
        <span class="lbl">Account:</span>
        <span class="val mono">${esc(op.account)}</span>
        ${op.uid || op.epoch ? `<span class="lbl">Server ID:</span><span class="val mono">${op.uid ? `UID ${op.uid}` : ""}${op.uid && op.epoch ? " · " : ""}${op.epoch ? `UIDVALIDITY ${op.epoch}` : ""}</span>` : ""}
      </div>
      <div class="inspector-notice ${op.state}">
        ${icon(op.state === "done" ? "check" : "alert", "tiny")}
        <div class="notice-text"><b>${esc(op.statusLabel)}:</b> ${esc(op.detail)}</div>
      </div>
      <div class="inspector-body">
        <div>${esc(op.guidance)}</div>
        <div class="inspector-actions">${inspectorActionsHTML(op)}</div>
        <div class="inspector-meta">
          <span>Record #${op.id} · Recorded ${esc(op.time)} UTC · Durable SQLite journal</span>
          <span>Uncertain remote mutations are never silently replayed on reconnect.</span>
        </div>
      </div>
    </section>
  `;
}

function render() {
  const unresolvedCount = operations.filter(isUnresolved).length;
  const attentionCount = operations.filter(isAttention).length;
  const queuedCount = operations.filter((o) => o.state === "queued").length;
  const doneCount = operations.filter((o) => o.state === "done").length;
  const list = filteredOps();

  if (list.length > 0 && !list.some((o) => o.id === selectedId)) {
    selectedId = list[0].id;
  }

  const bodyHTML =
    view === "full-table"
      ? `<div class="workspace full-table">${tableHTML(list)}</div>`
      : `<div class="workspace ${view}">${tableHTML(list)}${inspectorHTML(list)}</div>`;

  canvas.innerHTML = `
    <div class="app">
      <div class="left-shell">
        <div class="sidebar-head">
          <div class="window-buttons" aria-hidden="true"><i></i><i></i><i></i></div>
          <button class="circle-btn" title="Hide sidebar · ⌥⌘S" data-demo="Toggle sidebar">${icon("sidebar")}</button>
        </div>
        <div class="left-body">
          ${activityBarHTML(unresolvedCount, attentionCount)}
          ${sidebarHTML(unresolvedCount)}
        </div>
      </div>
      <div class="main-shell">
        ${toolbarHTML(unresolvedCount, attentionCount, queuedCount, doneCount)}
        ${bodyHTML}
      </div>
      <div class="statusbar">
        <span>Local archive ready · ${unresolvedCount} unresolved operation${unresolvedCount === 1 ? "" : "s"}</span>
        <span>Every 5 minutes · ⌘R Sync · ↑ ↓ Navigate</span>
      </div>
    </div>
  `;

  document.querySelectorAll("[data-view]").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.view === view);
    btn.setAttribute("aria-pressed", String(btn.dataset.view === view));
  });

  ["note-number", "note-title", "note-body"].forEach((id, idx) => {
    const el = document.getElementById(id);
    if (el) el.textContent = NOTES[view][idx];
  });

  fit();
}

function fit() {
  const scale = stage.clientWidth / 1440;
  canvas.style.transform = `scale(${scale})`;
  stage.style.height = `${820 * scale}px`;
}

let toastTimer;
function toast(message) {
  const el = document.getElementById("feedback");
  el.textContent = message;
  el.classList.add("visible");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.remove("visible"), 3600);
}

function handleOpAction(action, id) {
  const op = operations.find((o) => o.id === id);
  if (!op) return;

  if (action === "confirm-dismiss" || action === "confirm-retry") {
    pendingConfirmId = id;
    selectedId = id;
    render();
    return;
  }

  pendingConfirmId = null;
  if (action === "cancel" || action === "dismiss" || action === "discard") {
    operations = operations.filter((o) => o.id !== id);
    checkedIds.delete(id);
    toast(
      action === "cancel"
        ? `Cancelled “${op.subject}”`
        : action === "dismiss"
          ? `Dismissed “${op.subject}”`
          : `Discarded tag edit on “${op.subject}”`,
    );
  } else if (action === "retry") {
    op.state = "queued";
    op.statusLabel = "Queued";
    op.detail = "Re-queued for next Sync.";
    toast(`Re-queued “${op.subject}” for Sync`);
  }
  render();
}

function runSync() {
  let completed = 0;
  operations.forEach((op) => {
    if (op.state === "queued") {
      op.state = "done";
      op.statusLabel = "Done";
      op.detail = "Acknowledged by server just now.";
      op.guidance = "Completed cleanly during Sync.";
      op.time = "Now";
      checkedIds.delete(op.id);
      completed++;
    }
  });
  toast(
    completed > 0
      ? `Sync completed ${completed} queued operation${completed === 1 ? "" : "s"}`
      : "No queued operations to sync",
  );
  render();
}

document.querySelectorAll("[data-view]").forEach((btn) => {
  btn.addEventListener("click", () => {
    view = btn.dataset.view;
    pendingConfirmId = null;
    render();
  });
});

document.getElementById("theme").addEventListener("click", (e) => {
  const dark = document.body.classList.toggle("dark");
  e.target.textContent = dark ? "Light appearance" : "Dark appearance";
});

document.getElementById("density").addEventListener("change", (e) => {
  document.body.classList.toggle("comfortable", e.target.value === "comfortable");
});

document.getElementById("reset-demo").addEventListener("click", () => {
  operations = structuredClone(INITIAL_OPERATIONS);
  checkedIds.clear();
  pendingConfirmId = null;
  filter = "all";
  searchQuery = "";
  selectedId = 101;
  render();
  toast("Sample operations restored");
});

document.getElementById("pick").addEventListener("click", async () => {
  const label = NOTES[view][1];
  const summary = `Moonmail operations & activity bar mockup: ${view} (${label})`;
  const data = {
    direction: view,
    appearance: document.body.classList.contains("dark") ? "dark" : "light",
    density: document.getElementById("density").value,
  };
  if (window.herdr?.send) {
    window.herdr.send(summary, data);
    toast("Choice ready in the notes panel — press Send to agent.");
  } else {
    try {
      await navigator.clipboard.writeText(`${summary}\n${JSON.stringify(data)}`);
      toast("Choice copied — paste it into the conversation.");
    } catch {
      toast(`${summary} — tell me your choice in chat.`);
    }
  }
});

canvas.addEventListener("click", (e) => {
  const opBtn = e.target.closest("[data-op-action]");
  if (opBtn) {
    e.stopPropagation();
    handleOpAction(opBtn.dataset.opAction, Number(opBtn.dataset.opId));
    return;
  }

  const checkBtn = e.target.closest("[data-check]");
  if (checkBtn) {
    e.stopPropagation();
    const id = Number(checkBtn.dataset.check);
    if (checkedIds.has(id)) checkedIds.delete(id);
    else checkedIds.add(id);
    render();
    return;
  }

  const filterBtn = e.target.closest("[data-filter]");
  if (filterBtn) {
    filter = filterBtn.dataset.filter;
    pendingConfirmId = null;
    render();
    return;
  }

  const sortBtn = e.target.closest("[data-sort]");
  if (sortBtn) {
    const key = sortBtn.dataset.sort;
    sortAsc = sortKey === key ? !sortAsc : true;
    sortKey = key;
    render();
    return;
  }

  const actionBtn = e.target.closest("[data-action]");
  if (actionBtn) {
    const act = actionBtn.dataset.action;
    if (act === "sync") runSync();
    else if (act === "close-confirm") {
      pendingConfirmId = null;
      render();
    } else if (act === "clear-checked") {
      checkedIds.clear();
      render();
    } else if (act === "bulk-cancel") {
      const n = checkedIds.size;
      operations = operations.filter((o) => !checkedIds.has(o.id));
      checkedIds.clear();
      toast(`Cancelled ${n} selected operation${n === 1 ? "" : "s"}`);
      render();
    } else if (act === "toggle-all") {
      const cancelable = filteredOps().filter(isBulkCancelable);
      const all = cancelable.length > 0 && cancelable.every((o) => checkedIds.has(o.id));
      if (all) cancelable.forEach((o) => checkedIds.delete(o.id));
      else cancelable.forEach((o) => checkedIds.add(o.id));
      render();
    }
    return;
  }

  const demoBtn = e.target.closest("[data-demo]");
  if (demoBtn) {
    toast(`${demoBtn.dataset.demo} · preview control`);
    return;
  }

  const row = e.target.closest("[data-row]");
  if (row) {
    selectedId = Number(row.dataset.row);
    pendingConfirmId = null;
    render();
  }
});

canvas.addEventListener("input", (e) => {
  if (e.target.id === "op-search") {
    const pos = e.target.selectionStart;
    searchQuery = e.target.value;
    render();
    const input = document.getElementById("op-search");
    if (input) {
      input.focus();
      if (pos !== null) input.setSelectionRange(pos, pos);
    }
  }
});

canvas.addEventListener("keydown", (e) => {
  if (e.target.id === "op-search") return;
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    const list = filteredOps();
    if (list.length === 0) return;
    e.preventDefault();
    const idx = list.findIndex((o) => o.id === selectedId);
    const next =
      e.key === "ArrowDown"
        ? Math.min(list.length - 1, idx + 1)
        : Math.max(0, idx - 1);
    selectedId = list[next].id;
    render();
  }
});

new ResizeObserver(fit).observe(stage);
renderMiniRails();
render();
