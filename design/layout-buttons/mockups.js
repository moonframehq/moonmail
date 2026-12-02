const state = {
  layout: "mail",
  screen: "operations",
  opsFilter: "all",
  opsQuery: "",
  opsSelected: "move:3",
  opsChecked: new Set(),
  readerSource: null,
  safetyTab: "overview",
  syncMinutes: "15",
  renderer: "webkit",
};

const LAYOUT_META = {
  mail: {
    name: "Mail.app",
    spec: "Mail.app · 32 / 26px · pill r999",
    desc: "Full pill capsules (999px) matching Mail.app's toolbar groups, circular icon buttons, and pill search bar.",
    surface: "chrome",
  },
  mailmate: {
    name: "MailMate",
    spec: "MailMate · 28 / 24px · box r6 / r5",
    desc: "Crisp compact boxes (6px / 5px) matching MailMate's 28px flat toolbar and white bordered filter field.",
    surface: "chrome",
  },
  moonmail: {
    name: "Moonmail",
    spec: "Moonmail · 30 / 26px · square r8 / r7",
    desc: "Clean rounded squares (8px / 7px) on paper chrome matching Moonmail's Compose button and square groups.",
    surface: "paper",
  },
};

const OPERATIONS = [
  {
    key: "move:3",
    id: 3,
    kind: "Move",
    subject: "Notes from the coast",
    route: "INBOX → Trash",
    account: "fabien@pen.so",
    serverId: "UID 168 · UIDVALIDITY 1605004678",
    state: "failed",
    status: "Failed",
    tone: "danger",
    detail: "Destination folder disappeared; choose an active folder.",
    guidance: "The original message remains safely in INBOX. Cancel this failed transfer to clear it.",
    cancelable: true,
    actions: [
      { label: "Cancel failed operation", variant: "danger" },
      { label: "Show message", variant: "default" },
    ],
  },
  {
    key: "move:2",
    id: 2,
    kind: "Move",
    subject: "Re: miami this winter",
    route: "Drafts → Trash",
    account: "fabien@pen.so",
    serverId: "UID 166 · UIDVALIDITY 1605004678",
    state: "unknown",
    status: "Uncertain",
    tone: "warn",
    detail: "Response lost. Sync and inspect both folders before dismissing.",
    guidance: "Uncertain transfers are never automatically repeated. Run Sync and check both Drafts and Trash before dismissing.",
    cancelable: false,
    actions: [
      { label: "I checked both folders — dismiss", variant: "warn" },
      { label: "Show message", variant: "default" },
    ],
  },
  {
    key: "move:4",
    id: 4,
    kind: "Move",
    subject: "A quieter place to work",
    route: "INBOX → Archive",
    account: "fabien@pen.so",
    serverId: "UID 171 · UIDVALIDITY 1605004678",
    state: "queued",
    status: "Queued",
    tone: "accent",
    detail: "Waiting for next Sync.",
    guidance: "Queued moves survive app restart and upload on the next Sync (up to 100 per run).",
    cancelable: true,
    actions: [
      { label: "Cancel operation", variant: "default" },
      { label: "Show message", variant: "default" },
    ],
  },
  {
    key: "move:1",
    id: 1,
    kind: "Move",
    subject: "Reminder: Your $1.00 in Amazon digital rewards expires in 2 weeks",
    route: "INBOX → Archive",
    account: "fabien@pen.so",
    serverId: "UID 159 · UIDVALIDITY 1605004678",
    state: "done",
    status: "Done",
    tone: "ok",
    detail: "Server acknowledged UID MOVE; destination refresh follows",
    guidance: "Transfer completed and recorded in the durable local journal.",
    cancelable: false,
    actions: [{ label: "Show message", variant: "default" }],
  },
];

const PATHS = {
  "panel-left": "M3 5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5Z M9 3v18",
  "square-pen": "M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7 M18.375 2.625a1 1 0 0 1 3 3l-9.013 9.014a2 2 0 0 1-.853.505l-2.873.84a.5.5 0 0 1-.62-.62l.84-2.873a2 2 0 0 1 .506-.852z",
  reply: "M9 17 4 12l5-5 M20 18v-2a4 4 0 0 0-4-4H4",
  "reply-all": "M7 17 2 12l5-5 M12 17l-5-5 5-5 M22 18v-2a4 4 0 0 0-4-4H7",
  forward: "m15 17 5-5-5-5 M4 18v-2a4 4 0 0 1 4-4h12",
  archive: "M2 4h20v4H2z M4 8v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8 M10 12h4",
  "trash-2": "M3 6h18 M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2 M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6 M10 11v6 M14 11v6",
  "folder-open": "m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2",
  flag: "M4 15s1-1 4-1 5 2 8 2 4-1 4-1V3s-1 1-4 1-5-2-8-2-4 1-4 1z M4 22v-7",
  "mail-open": "M21.2 8.4c.5.38.8.97.8 1.6v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V10a2 2 0 0 1 .8-1.6l8-6a2 2 0 0 1 2.4 0l8 6Z M22 10-8.97 5.7a1.94 1.94 0 0 1-2.06 0L2 10",
  "list-tree": "M21 12h-8 M21 6H8 M21 18h-8 M3 6v4c0 1.1.9 2 2 2h3 M3 10v6c0 1.1.9 2 2 2h3",
  "refresh-cw": "M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8 M21 3v5h-5 M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16 M8 16H3v5",
  search: "M11 3a8 8 0 1 0 0 16 8 8 0 1 0 0-16Z M21 21l-4.3-4.3",
  bot: "M12 8V4H8 M4 8h16a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2Z M2 14h2 M20 14h2 M15 13v2 M9 13v2",
  shield: "M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z",
  paperclip: "m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48",
  send: "m22 2-7 20-4-9-9-4Z M22 2 11 13",
  "chevron-down": "m6 9 6 6 6-6",
  "zoom-in": "M11 3a8 8 0 1 0 0 16 8 8 0 1 0 0-16Z M21 21l-4.3-4.3 M11 8v6 M8 11h6",
  "zoom-out": "M11 3a8 8 0 1 0 0 16 8 8 0 1 0 0-16Z M21 21l-4.3-4.3 M8 11h6",
  list: "M8 6h13 M8 12h13 M8 18h13 M3 6h.01 M3 12h.01 M3 18h.01",
  check: "m5 12 5 5L20 7",
  "octagon-alert": "M12 8v4 M12 16h.01 M7.86 2h8.28L22 7.86v8.28L16.14 22H7.86L2 16.14V7.86z",
  image: "M3 5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5Z M9 9a2 2 0 1 0 0 4 2 2 0 0 0 0-4Z M21 15l-3.086-3.086a2 2 0 0 0-2.828 0L6 21",
  lock: "M7 11V7a5 5 0 0 1 10 0v4 M5 11h14a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2Z",
};

function icon(name, cls = "") {
  return `<svg class="ic ${cls}" viewBox="0 0 24 24" aria-hidden="true"><path d="${PATHS[name] || ""}"/></svg>`;
}

function lbtn({ layout, variant = "default", label = "", iconName = "", compact = false, on = false, disabled = false, attrs = "" }) {
  const iconOnly = Boolean(iconName && !label);
  const cls = [
    "mm-btn",
    `l-${layout}`,
    `v-${variant}`,
    compact ? "compact" : "",
    iconOnly ? "icon-only" : "",
    on ? "is-on" : "",
  ]
    .filter(Boolean)
    .join(" ");
  const ic = iconName ? icon(iconName, compact ? "ic-12" : "ic-13") : "";
  const txt = label ? `<span>${label}</span>` : "";
  return `<button type="button" class="${cls}" ${disabled ? "disabled" : ""} ${attrs}>${ic}${txt}</button>`;
}

function lseg({ layout, compact = false, selected, options, dataAttr }) {
  const cls = ["mm-seg", `l-${layout}`, compact ? "compact" : ""].filter(Boolean).join(" ");
  const items = options
    .map((o) => {
      const sel = o.id === selected ? "is-selected" : "";
      const cnt = o.count !== undefined ? `<span class="mm-seg-count">${o.count}</span>` : "";
      return `<button type="button" class="mm-seg-btn ${sel}" ${dataAttr ? `${dataAttr}="${o.id}"` : ""}><span>${o.label}</span>${cnt}</button>`;
    })
    .join("");
  return `<div class="${cls}">${items}</div>`;
}

function lsearch({ layout, placeholder, value = "", width = 185, id = "" }) {
  return `<div class="mm-search l-${layout}" style="width:${width}px">
    ${icon("search", "ic-13")}
    <input ${id ? `id="${id}"` : ""} type="text" placeholder="${placeholder}" value="${value.replace(/"/g, "&quot;")}" />
  </div>`;
}

function renderTopToolbar(layout, title, subtitle) {
  if (layout === "mail") {
    return `<div class="mm-toolbar l-mail">
      <div class="mm-lights"><i></i><i></i><i></i></div>
      <button class="mail-circle-btn">${icon("panel-left")}</button>
      <div style="display:flex;flex-direction:column;line-height:1.2">
        <strong style="font-size:13.5px">${title}</strong>
        <span style="font-size:11px;color:var(--mm-muted-fg)">${subtitle}</span>
      </div>
      <div class="mm-spacer"></div>
      <button class="mail-circle-btn">${icon("square-pen")}</button>
      <div class="mail-capsule">
        <button class="mail-capsule-btn">${icon("reply")}</button><span class="mail-capsule-sep"></span>
        <button class="mail-capsule-btn">${icon("reply-all")}</button><span class="mail-capsule-sep"></span>
        <button class="mail-capsule-btn">${icon("forward")}</button>
      </div>
      <div class="mail-capsule">
        <button class="mail-capsule-btn">${icon("archive")}</button><span class="mail-capsule-sep"></span>
        <button class="mail-capsule-btn">${icon("trash-2")}</button><span class="mail-capsule-sep"></span>
        <button class="mail-capsule-btn">${icon("folder-open")}</button>
      </div>
      <div class="mail-capsule">
        <button class="mail-capsule-btn">${icon("flag", "ic-flag")}</button><span class="mail-capsule-sep"></span>
        <button class="mail-capsule-btn">${icon("mail-open")}</button>
      </div>
      <div class="mail-capsule">
        <button class="mail-capsule-btn">${icon("list-tree")}</button><span class="mail-capsule-sep"></span>
        <button class="mail-capsule-btn">${icon("refresh-cw")}</button>
      </div>
      ${lsearch({ layout: "mail", placeholder: "Search", width: 155 })}
      <button class="mail-circle-btn">${icon("bot")}</button>
    </div>`;
  }
  if (layout === "mailmate") {
    return `<div class="mm-toolbar l-mailmate">
      <div class="mm-lights"><i></i><i></i><i></i></div>
      <button class="mail-tool-flat">${icon("panel-left")}</button>
      <span class="mail-tool-divider"></span>
      <button class="mail-tool-flat">${icon("square-pen")}</button>
      <span class="mail-tool-divider"></span>
      <button class="mail-tool-flat">${icon("reply")}</button>
      <button class="mail-tool-flat">${icon("reply-all")}</button>
      <button class="mail-tool-flat">${icon("forward")}</button>
      <span class="mail-tool-divider"></span>
      <button class="mail-tool-flat">${icon("archive")}</button>
      <button class="mail-tool-flat">${icon("trash-2")}</button>
      <button class="mail-tool-flat">${icon("folder-open")}</button>
      <span class="mail-tool-divider"></span>
      <button class="mail-tool-flat">${icon("flag", "ic-flag")}</button>
      <button class="mail-tool-flat">${icon("mail-open")}</button>
      <button class="mail-tool-flat">${icon("refresh-cw")}</button>
      <div class="mm-spacer"></div>
      <strong style="font-size:13px">${title}</strong>
      <span style="font-size:12px;color:var(--mm-muted-fg);margin-left:5px">· ${subtitle}</span>
      <div class="mm-spacer"></div>
      ${lsearch({ layout: "mailmate", placeholder: "Search messages", width: 170 })}
      <button class="mail-tool-flat">${icon("bot")}</button>
    </div>`;
  }
  return `<div class="mm-toolbar l-moonmail">
    <div class="mm-lights"><i></i><i></i><i></i></div>
    <strong style="font-size:15px">${title}</strong>
    <span style="font-size:11px;color:var(--mm-muted-fg);background:var(--mm-fg-08);padding:2px 8px;border-radius:999px">${subtitle}</span>
    <div class="mm-spacer"></div>
    <button class="mail-compose-accent">${icon("square-pen", "ic-14")}<span>Compose</span></button>
    <div class="mail-sq-group">
      <button class="mail-sq-btn">${icon("reply", "ic-14")}</button>
      <button class="mail-sq-btn">${icon("reply-all", "ic-14")}</button>
      <button class="mail-sq-btn">${icon("forward", "ic-14")}</button>
    </div>
    <div class="mail-sq-group">
      <button class="mail-sq-btn">${icon("archive", "ic-14")}</button>
      <button class="mail-sq-btn">${icon("trash-2", "ic-14")}</button>
      <button class="mail-sq-btn">${icon("folder-open", "ic-14")}</button>
    </div>
    <div class="mail-sq-group">
      <button class="mail-sq-btn">${icon("flag", "ic-14 ic-flag")}</button>
      <button class="mail-sq-btn">${icon("list-tree", "ic-14")}</button>
      <button class="mail-sq-btn">${icon("refresh-cw", "ic-14")}</button>
    </div>
    ${lsearch({ layout: "moonmail", placeholder: "Search", width: 150 })}
    <button class="mail-sq-btn">${icon("bot", "ic-14")}</button>
  </div>`;
}

function renderOpsBar(layout, { filter = state.opsFilter, query = state.opsQuery, interactive = true } = {}) {
  const attentionCount = OPERATIONS.filter((o) => o.state === "failed" || o.state === "unknown").length;
  const queuedCount = OPERATIONS.filter((o) => o.state === "queued").length;
  const doneCount = OPERATIONS.filter((o) => o.state === "done").length;

  return `<div class="ops-bar l-${layout}">
    ${lseg({
      layout,
      selected: filter,
      dataAttr: interactive ? "data-ops-filter" : "",
      options: [
        { id: "all", label: "All", count: OPERATIONS.length },
        { id: "attention", label: "Needs attention", count: attentionCount },
        { id: "queued", label: "Queued", count: queuedCount },
        { id: "done", label: "Done", count: doneCount },
      ],
    })}
    <span class="ops-summary">${attentionCount} need attention · ${queuedCount} queued</span>
    <div class="mm-spacer"></div>
    ${lbtn({
      layout,
      variant: queuedCount > 0 ? "primary" : "default",
      label: queuedCount > 0 ? `Sync now (${queuedCount})` : "Sync now",
      iconName: "refresh-cw",
      attrs: `data-demo="Sync now (${LAYOUT_META[layout].name})"`,
    })}
    ${lbtn({
      layout,
      variant: "ghost",
      label: "Tags…",
      attrs: `data-demo="Open Tags (${LAYOUT_META[layout].name})"`,
    })}
    ${lsearch({
      layout,
      id: interactive ? "ops-filter-input" : "",
      placeholder: "Filter operations…",
      value: query,
      width: 190,
    })}
  </div>`;
}

function renderOperationsScreen(layout) {
  const q = state.opsQuery.trim().toLowerCase();
  const filtered = OPERATIONS.filter((op) => {
    const matchTab =
      state.opsFilter === "all" ||
      (state.opsFilter === "attention" && (op.state === "failed" || op.state === "unknown")) ||
      (state.opsFilter === "queued" && op.state === "queued") ||
      (state.opsFilter === "done" && op.state === "done");
    if (!matchTab) return false;
    if (!q) return true;
    return `${op.kind} ${op.subject} ${op.route} ${op.account} ${op.status}`.toLowerCase().includes(q);
  });

  const selected = filtered.find((o) => o.key === state.opsSelected) || filtered[0] || null;
  const checkedCount = [...state.opsChecked].filter((k) => filtered.some((o) => o.key === k)).length;

  const bulkBar =
    checkedCount > 0
      ? `<div class="mm-bar" style="background:var(--mm-accent-10);height:36px">
          <strong style="font-size:12px;color:var(--mm-accent)">${checkedCount} ${checkedCount === 1 ? "operation" : "operations"} checked</strong>
          <div class="mm-spacer"></div>
          ${lbtn({ layout, compact: true, variant: "danger", label: `Cancel selected (${checkedCount})`, attrs: `data-demo="Cancelled ${checkedCount} operations"` })}
          ${lbtn({ layout, compact: true, variant: "ghost", label: "Clear selection", attrs: `data-clear-ops="1"` })}
        </div>`
      : "";

  const rowsHtml = filtered
    .map((op) => {
      const isSel = selected && selected.key === op.key;
      const isChk = state.opsChecked.has(op.key);
      return `<tr class="${isSel ? "selected" : ""}" data-ops-row="${op.key}">
        <td style="width:28px;text-align:center">
          ${op.cancelable ? `<button type="button" data-ops-check="${op.key}" style="color:${isChk ? "var(--mm-accent)" : "var(--mm-muted-fg)"}">${isChk ? "☑" : "□"}</button>` : `<span style="color:var(--mm-muted-fg)">·</span>`}
        </td>
        <td style="width:22px;text-align:center"><span class="ops-dot ${op.tone}"></span></td>
        <td style="width:96px">${icon("folder-open", "ic-12 ic-muted")} <span style="margin-left:3px">${op.kind}</span></td>
        <td>${op.subject}</td>
        <td style="width:155px;color:var(--mm-muted-fg)">${op.route}</td>
        <td style="width:130px;color:var(--mm-muted-fg)">${op.account}</td>
        <td style="width:104px"><span class="ops-pill ${op.tone}">${op.status}</span></td>
      </tr>`;
    })
    .join("");

  const inspectorHtml = selected
    ? `<div class="inspector-head">
        <div class="inspector-row"><span>Action:</span><span>${selected.kind} · ${selected.status}</span></div>
        <div class="inspector-row"><span>Target:</span><span>${selected.subject}</span></div>
        <div class="inspector-row"><span>Route:</span><span>${selected.route}</span></div>
        <div class="inspector-row"><span>Account:</span><span>${selected.account}</span></div>
        <div class="inspector-row"><span>Server ID:</span><span>${selected.serverId}</span></div>
      </div>
      <div class="inspector-notice ${selected.tone}">
        ${icon(selected.tone === "ok" ? "check" : "octagon-alert", "ic-14")}
        <span>${selected.status}: ${selected.detail}</span>
      </div>
      <div class="inspector-body">
        <div>${selected.guidance}</div>
        <div class="inspector-actions">
          ${selected.actions
            .map((a) => lbtn({ layout, compact: true, variant: a.variant, label: a.label, attrs: `data-demo="${a.label}"` }))
            .join("")}
        </div>
        <div class="inspector-meta">
          Record #${selected.id} · Durable SQLite journal<br/>
          Uncertain remote mutations are never automatically repeated.
        </div>
      </div>`
    : `<div style="padding:28px;color:var(--mm-muted-fg);text-align:center">No operations match this filter.</div>`;

  return `<div class="window-frame">
    ${renderTopToolbar(layout, "Mail Operations", "2 unresolved")}
    <div class="ops-banner">
      <span>500 message(s) checked · thread rows select only their representative</span>
      <div class="mm-spacer"></div>
      ${lbtn({ layout, compact: true, variant: "ghost", label: "Clear selection", attrs: `data-demo="Cleared selection"` })}
    </div>
    ${renderOpsBar(layout)}
    ${bulkBar}
    <div class="ops-split">
      <div class="ops-table-pane">
        <table class="ops-table">
          <thead>
            <tr>
              <th style="width:28px;text-align:center">□</th>
              <th style="width:22px;text-align:center">●</th>
              <th style="width:96px">Action</th>
              <th>Subject / Item</th>
              <th style="width:155px">Folder / Route</th>
              <th style="width:130px">Account</th>
              <th style="width:104px">Status ⌄</th>
            </tr>
          </thead>
          <tbody>${rowsHtml}</tbody>
        </table>
        <div class="ops-footer">
          <span>${filtered.length} ${filtered.length === 1 ? "operation" : "operations"} shown · unresolved first · up to 100 per group</span>
          <span>Queued changes survive restart</span>
        </div>
      </div>
      <div class="ops-inspector">${inspectorHtml}</div>
    </div>
  </div>`;
}

function renderReaderScreen(layout) {
  return `<div class="showcase-grid">
    <div class="surface-card full">
      <div class="surface-head">
        <strong>Reader toolbar, attachment chips &amp; privacy banners</strong>
        <span>main.luau · layout-button (compact) + icon-only zoom</span>
      </div>
      <div class="mm-bar chrome" style="padding:8px 12px">
        <span class="attachment-chip">
          ${icon("paperclip", "ic-12 ic-muted")}
          <strong>design-notes.pdf</strong>
          <span style="color:var(--mm-muted-fg)">184 KiB</span>
          ${lbtn({ layout, compact: true, variant: "ghost", label: "Quick Look", attrs: `data-demo="Quick Look"` })}
          ${lbtn({ layout, compact: true, variant: "ghost", label: "Save…", attrs: `data-demo="Save attachment"` })}
        </span>
        <span class="attachment-chip">
          ${icon("paperclip", "ic-12 ic-muted")}
          <strong>floorplan.png</strong>
          <span style="color:var(--mm-muted-fg)">640 KiB</span>
          ${lbtn({ layout, compact: true, variant: "ghost", label: "Quick Look", attrs: `data-demo="Quick Look"` })}
          ${lbtn({ layout, compact: true, variant: "ghost", label: "Save…", attrs: `data-demo="Save attachment"` })}
        </span>
      </div>
      <div class="mm-bar notice">
        <span class="safety-pill">${icon("shield", "ic-12")} Verified</span>
        <span style="font-size:11.5px;color:var(--mm-muted-fg)">HTML</span>
        <div class="mm-spacer"></div>
        ${lbtn({ layout, compact: true, variant: "ghost", label: "Unsubscribe…", attrs: `data-demo="Unsubscribe"` })}
        ${lbtn({ layout, compact: true, variant: "ghost", label: "Save .eml…", attrs: `data-demo="Save .eml"` })}
        ${lbtn({ layout, compact: true, variant: "ghost", label: "Links…", attrs: `data-demo="Links"` })}
        ${lbtn({ layout, compact: true, variant: "ghost", label: "Attachments…", attrs: `data-demo="Attachments"` })}
        ${lbtn({ layout, compact: true, variant: "ghost", label: "Raw", on: state.readerSource === "raw", attrs: `data-reader-src="raw"` })}
        ${lbtn({ layout, compact: true, variant: "ghost", label: "Source", on: state.readerSource === "html", attrs: `data-reader-src="html"` })}
        ${lbtn({ layout, compact: true, variant: "ghost", iconName: "zoom-out", attrs: `data-demo="Zoom out"` })}
        ${lbtn({ layout, compact: true, variant: "ghost", label: "100%", attrs: `data-demo="Actual size"` })}
        ${lbtn({ layout, compact: true, variant: "ghost", iconName: "zoom-in", attrs: `data-demo="Zoom in"` })}
        ${lbtn({ layout, compact: true, variant: "ghost", label: "Plain text", attrs: `data-demo="Switch to Plain text"` })}
      </div>
      <div class="mm-bar notice">
        ${icon("image", "ic-13 ic-muted")}
        <span style="font-size:12px">Remote images blocked for privacy</span>
        <div class="mm-spacer"></div>
        ${lbtn({ layout, compact: true, variant: "accent", label: "Load images", attrs: `data-demo="Load remote images"` })}
      </div>
      <div class="mm-bar notice">
        <span style="font-size:12px">Send a one-click unsubscribe request to lists.example.org?</span>
        <div class="mm-spacer"></div>
        ${lbtn({ layout, compact: true, variant: "primary", label: "Unsubscribe", attrs: `data-demo="One-click unsubscribe"` })}
        ${lbtn({ layout, compact: true, variant: "ghost", label: "Open page", attrs: `data-demo="Open unsubscribe page"` })}
        ${lbtn({ layout, compact: true, variant: "ghost", label: "Cancel", attrs: `data-demo="Cancel"` })}
      </div>
    </div>

    <div class="surface-card">
      <div class="surface-head">
        <strong>Correspondence header &amp; list pagination</strong>
        <span>main.luau · icon-only toggle + footer</span>
      </div>
      <div class="mm-bar chrome">
        <strong style="font-size:12.5px">Correspondence</strong>
        <div class="mm-spacer"></div>
        <span style="font-size:11.5px;color:var(--mm-muted-fg)">14 · anchor pinned</span>
        ${lbtn({ layout, compact: true, variant: "ghost", iconName: "list", on: true, attrs: `data-demo="Toggle Correspondence / Reply Thread"` })}
      </div>
      <div class="mm-bar chrome">
        <span style="font-size:11.5px;color:var(--mm-muted-fg)">100 messages shown</span>
        <div class="mm-spacer"></div>
        ${lbtn({ layout, compact: true, variant: "ghost", label: "First", attrs: `data-demo="First page"` })}
        ${lbtn({ layout, compact: true, variant: "ghost", label: "Previous", disabled: true })}
        ${lbtn({ layout, compact: true, variant: "ghost", label: "Next", attrs: `data-demo="Next page"` })}
      </div>
    </div>

    <div class="surface-card">
      <div class="surface-head">
        <strong>Calendar toolbar &amp; navigation</strong>
        <span>main.luau + calendars.luau</span>
      </div>
      <div class="mm-bar ${layout === "moonmail" ? "paper" : "chrome"}">
        ${lseg({
          layout,
          selected: "week",
          options: [
            { id: "day", label: "Day" },
            { id: "week", label: "Week" },
            { id: "month", label: "Month" },
            { id: "year", label: "Year" },
          ],
        })}
        <div class="mm-spacer"></div>
        ${lbtn({ layout, compact: true, label: "Sources", on: true, attrs: `data-demo="Toggle sources"` })}
        ${lbtn({ layout, compact: true, iconName: "refresh-cw", attrs: `data-demo="Refresh calendar"` })}
        ${lbtn({ layout, compact: true, label: "Today", attrs: `data-demo="Jump to Today"` })}
      </div>
    </div>
  </div>`;
}

function renderScreensShowcase(layout) {
  return `<div class="showcase-grid">
    <div class="surface-card">
      <div class="surface-head">
        <strong>Settings · Appearance, Reading &amp; Sync</strong>
        <span>mods/settings/main.luau</span>
      </div>
      <div class="setting-row">
        <div><div class="setting-title">Window layout</div><div class="setting-desc">Adapts buttons, segmented bars &amp; search fields</div></div>
        ${lseg({
          layout,
          compact: true,
          selected: layout,
          dataAttr: "data-layout",
          options: [
            { id: "mailmate", label: "MailMate" },
            { id: "mail", label: "Mail.app" },
            { id: "moonmail", label: "Moonmail" },
          ],
        })}
      </div>
      <div class="setting-row">
        <div><div class="setting-title">Message renderer</div><div class="setting-desc">Native GPUI or WebKit</div></div>
        ${lseg({
          layout,
          compact: true,
          selected: state.renderer,
          dataAttr: "data-renderer",
          options: [
            { id: "native", label: "Native" },
            { id: "webkit", label: "WebKit" },
          ],
        })}
      </div>
      <div class="setting-row">
        <div><div class="setting-title">Refresh all folders</div><div class="setting-desc">Background sync schedule</div></div>
        ${lseg({
          layout,
          compact: true,
          selected: state.syncMinutes,
          dataAttr: "data-sync-min",
          options: [
            { id: "0", label: "Manual" },
            { id: "5", label: "5 min" },
            { id: "15", label: "15 min" },
            { id: "30", label: "30 min" },
          ],
        })}
      </div>
      <div class="mm-bar card" style="padding:10px 14px">
        ${lbtn({ layout, variant: "primary", iconName: "refresh-cw", label: "Sync now", attrs: `data-demo="Settings Sync now"` })}
        ${lbtn({ layout, variant: "danger", label: "Stop Sync", attrs: `data-demo="Stop Sync"` })}
        <div class="mm-spacer"></div>
        ${lbtn({ layout, variant: "default", label: "Restore Defaults", attrs: `data-demo="Restore Defaults"` })}
      </div>
    </div>

    <div class="surface-card">
      <div class="surface-head">
        <strong>Mail Composer · Toolbar &amp; Footer</strong>
        <span>components/mail-compose-view.luau</span>
      </div>
      <div class="mm-bar chrome" style="height:52px;padding:0 14px">
        <div>
          <strong style="font-size:13px">Reply</strong>
          <div style="font-size:11px;color:var(--mm-muted-fg)">Saved locally as you type</div>
        </div>
        <div class="mm-spacer"></div>
        ${lbtn({ layout, compact: true, variant: "ghost", iconName: "paperclip", attrs: `data-demo="Attach files"` })}
        <div class="send-split l-${layout}">
          <button type="button" data-demo="Send message">${icon("send", "ic-14")}<span>Send</span></button>
          <span class="sep"></span>
          <button type="button" style="padding:0 9px" data-demo="Send options">${icon("chevron-down", "ic-12")}</button>
        </div>
      </div>
      <div class="mm-bar paper" style="padding:8px 14px">
        <span style="font-size:11.5px;color:var(--mm-muted-fg);width:42px">To</span>
        <span style="font-size:12.5px">"Clara Chen" &lt;clara@example.org&gt;</span>
        <div class="mm-spacer"></div>
        ${lbtn({ layout, compact: true, variant: "ghost", label: "Cc / Bcc", attrs: `data-demo="Toggle Cc / Bcc"` })}
      </div>
      <div class="mm-bar paper" style="padding:10px 14px;border-top:1px solid var(--mm-fg-08);margin-top:auto">
        ${lbtn({ layout, compact: true, variant: "ghost", iconName: "paperclip", attrs: `data-demo="Attach"` })}
        ${lbtn({ layout, compact: true, variant: "primary", label: "Markdown", attrs: `data-demo="Toggle Markdown"` })}
        ${lbtn({ layout, compact: true, variant: "default", iconName: "shield", label: "OpenPGP", attrs: `data-demo="Cycle security protocol"` })}
        ${lbtn({ layout, compact: true, variant: "accent", iconName: "lock", label: "Encrypt", on: true, attrs: `data-demo="Toggle Encrypt"` })}
        <div class="mm-spacer"></div>
        ${lbtn({ layout, compact: true, variant: "ghost", label: "Save & close", attrs: `data-demo="Save & close"` })}
        ${lbtn({ layout, compact: true, variant: "ghost", iconName: "trash-2", attrs: `data-demo="Discard draft"` })}
      </div>
    </div>

    <div class="surface-card">
      <div class="surface-head">
        <strong>Message Safety Inspector</strong>
        <span>mods/message-safety/main.luau</span>
      </div>
      <div class="mm-bar chrome" style="padding:8px 14px">
        ${lseg({
          layout,
          selected: state.safetyTab,
          dataAttr: "data-safety-tab",
          options: [
            { id: "overview", label: "Safety Checks", count: 7 },
            { id: "route", label: "Route & Gates", count: 3 },
            { id: "headers", label: "Raw Headers", count: 14 },
          ],
        })}
      </div>
      <div style="padding:14px;font-size:12px;color:var(--mm-muted-fg)">
        DMARC pass · DKIM aligned · SPF pass · TLS 1.3 across 3 hops
      </div>
      <div class="mm-bar chrome" style="padding:10px 14px;margin-top:auto">
        ${lbtn({ layout, compact: true, variant: "default", label: "Copy safety report", attrs: `data-demo="Copied safety report"` })}
        ${lbtn({ layout, compact: true, variant: "ghost", label: "Inspect raw headers", attrs: `data-safety-tab="headers"` })}
        <div class="mm-spacer"></div>
        ${lbtn({ layout, compact: true, variant: "primary", label: "Done", attrs: `data-demo="Close safety sheet"` })}
      </div>
    </div>

    <div class="surface-card">
      <div class="surface-head">
        <strong>Mail Assistant &amp; Send Approval</strong>
        <span>mods/mail-agent/main.luau</span>
      </div>
      <div class="mm-bar paper" style="padding:6px 12px">
        ${icon("bot", "ic-14")}
        <strong style="font-size:12.5px">Assistant</strong>
        <div class="mm-spacer"></div>
        ${lbtn({ layout, compact: true, variant: "default", label: "New chat", attrs: `data-demo="New chat"` })}
      </div>
      <div class="mm-bar paper" style="padding:5px 12px">
        ${lbtn({ layout, compact: true, variant: "ghost", label: "A−", attrs: `data-demo="Smaller text"` })}
        ${lbtn({ layout, compact: true, variant: "ghost", label: "A+", attrs: `data-demo="Larger text"` })}
        ${lbtn({ layout, compact: true, variant: "ghost", label: "Prompt", on: true, attrs: `data-demo="Toggle prompt"` })}
        ${lbtn({ layout, compact: true, variant: "ghost", iconName: "list", attrs: `data-demo="Activity log"` })}
      </div>
      <div class="approval-card">
        <strong style="font-size:12.5px">Send this message?</strong>
        <div class="approval-body">Thursday works. I'll bring my notes and the revised drawings.</div>
        <div style="display:flex;align-items:center;gap:6px;margin-top:4px">
          ${lbtn({ layout, compact: true, variant: "ghost", label: "Review", attrs: `data-demo="Open in composer"` })}
          <div class="mm-spacer"></div>
          ${lbtn({ layout, compact: true, variant: "danger", label: "Deny", attrs: `data-demo="Denied send"` })}
          ${lbtn({ layout, compact: true, variant: "primary", label: "Send", attrs: `data-demo="Approved send"` })}
        </div>
      </div>
    </div>
  </div>`;
}

function renderCompareScreen() {
  const layouts = ["mail", "mailmate", "moonmail"];
  return `<div class="compare-stack">
    ${layouts
      .map((l) => {
        const meta = LAYOUT_META[l];
        return `<section class="compare-card ${state.layout === l ? "is-selected" : ""}" data-pick-layout="${l}">
          <div class="compare-head">
            <div>
              <strong>${meta.name}</strong>
              <span style="margin-left:10px">${meta.spec}</span>
            </div>
            <span>${meta.desc}</span>
          </div>
          ${renderOpsBar(l, { filter: "all", query: "", interactive: false })}
          <div class="compare-palette ${meta.surface}">
            ${lbtn({ layout: l, variant: "primary", iconName: "refresh-cw", label: "Sync now (1)" })}
            ${lbtn({ layout: l, variant: "default", label: "Show message" })}
            ${lbtn({ layout: l, variant: "accent", iconName: "image", label: "Load images" })}
            ${lbtn({ layout: l, variant: "warn", label: "Dismiss uncertain" })}
            ${lbtn({ layout: l, variant: "danger", iconName: "trash-2", label: "Cancel failed" })}
            ${lbtn({ layout: l, variant: "ghost", label: "Tags…" })}
            ${lbtn({ layout: l, variant: "ghost", label: "Raw", on: true })}
            ${lbtn({ layout: l, variant: "ghost", iconName: "zoom-in" })}
            ${lbtn({ layout: l, variant: "default", label: "Disabled", disabled: true })}
          </div>
        </section>`;
      })
      .join("")}
  </div>`;
}

function render() {
  const meta = LAYOUT_META[state.layout];
  document.getElementById("layout-spec-pill").textContent = meta.spec;
  document.querySelectorAll("[data-layout]").forEach((b) => {
    b.setAttribute("aria-selected", String(b.dataset.layout === state.layout));
  });
  document.querySelectorAll("[data-screen]").forEach((b) => {
    b.setAttribute("aria-selected", String(b.dataset.screen === state.screen));
  });

  const root = document.getElementById("stage-root");
  if (state.screen === "operations") root.innerHTML = renderOperationsScreen(state.layout);
  else if (state.screen === "reader") root.innerHTML = renderReaderScreen(state.layout);
  else if (state.screen === "screens") root.innerHTML = renderScreensShowcase(state.layout);
  else root.innerHTML = renderCompareScreen();

  bindDynamic();
}

let noticeTimer;
function notify(msg) {
  const el = document.getElementById("notice");
  el.textContent = msg;
  el.classList.add("visible");
  clearTimeout(noticeTimer);
  noticeTimer = setTimeout(() => el.classList.remove("visible"), 3600);
}

function bindDynamic() {
  document.querySelectorAll("[data-ops-filter]").forEach((el) => {
    el.addEventListener("click", () => {
      state.opsFilter = el.dataset.opsFilter;
      render();
    });
  });

  const filterInput = document.getElementById("ops-filter-input");
  if (filterInput) {
    filterInput.addEventListener("input", (e) => {
      const pos = e.target.selectionStart;
      state.opsQuery = e.target.value;
      render();
      const next = document.getElementById("ops-filter-input");
      if (next) {
        next.focus();
        next.setSelectionRange(pos, pos);
      }
    });
  }

  document.querySelectorAll("[data-ops-row]").forEach((row) => {
    row.addEventListener("click", () => {
      state.opsSelected = row.dataset.opsRow;
      render();
    });
  });

  document.querySelectorAll("[data-ops-check]").forEach((btn) => {
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      const k = btn.dataset.opsCheck;
      if (state.opsChecked.has(k)) state.opsChecked.delete(k);
      else state.opsChecked.add(k);
      render();
    });
  });

  document.querySelectorAll("[data-clear-ops]").forEach((btn) => {
    btn.addEventListener("click", () => {
      state.opsChecked.clear();
      render();
    });
  });

  document.querySelectorAll("[data-reader-src]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const v = btn.dataset.readerSrc;
      state.readerSource = state.readerSource === v ? null : v;
      render();
    });
  });

  document.querySelectorAll("[data-safety-tab]").forEach((btn) => {
    btn.addEventListener("click", () => {
      state.safetyTab = btn.dataset.safetyTab;
      render();
    });
  });

  document.querySelectorAll("[data-renderer]").forEach((btn) => {
    btn.addEventListener("click", () => {
      state.renderer = btn.dataset.renderer;
      render();
    });
  });

  document.querySelectorAll("[data-sync-min]").forEach((btn) => {
    btn.addEventListener("click", () => {
      state.syncMinutes = btn.dataset.syncMin;
      render();
    });
  });

  document.querySelectorAll("[data-pick-layout]").forEach((card) => {
    card.addEventListener("click", () => {
      state.layout = card.dataset.pickLayout;
      render();
    });
  });

  document.querySelectorAll("[data-layout]").forEach((btn) => {
    if (btn.closest(".host-seg")) return;
    btn.addEventListener("click", () => {
      state.layout = btn.dataset.layout;
      render();
    });
  });

  document.querySelectorAll("[data-demo]").forEach((btn) => {
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      notify(btn.dataset.demo);
    });
  });
}

document.querySelectorAll(".host-seg [data-layout]").forEach((btn) => {
  btn.addEventListener("click", () => {
    state.layout = btn.dataset.layout;
    render();
  });
});

document.querySelectorAll(".host-seg [data-screen]").forEach((btn) => {
  btn.addEventListener("click", () => {
    state.screen = btn.dataset.screen;
    render();
  });
});

const themeBtn = document.getElementById("theme");
themeBtn.addEventListener("click", () => {
  const dark = document.body.classList.toggle("dark");
  themeBtn.textContent = dark ? "Light appearance" : "Dark appearance";
});

document.getElementById("approve").addEventListener("click", async () => {
  const summary = `Reviewed layout-matched buttons & Mail Operations mockup (${LAYOUT_META[state.layout].name}, ${state.screen}).`;
  const data = {
    layout: state.layout,
    screen: state.screen,
    appearance: document.body.classList.contains("dark") ? "dark" : "light",
  };
  if (window.herdr?.send) {
    window.herdr.send(summary, data);
    notify("Ready in the notes panel — press Send to agent.");
  } else {
    try {
      await navigator.clipboard.writeText(summary);
      notify("Copied summary to clipboard.");
    } catch {
      notify(summary);
    }
  }
});

render();
