const state = {
  layout: "mail", // "mail" | "mailmate" | "moonmail"
  syncState: "active", // "active" | "live" | "stopped"
  forceHover: false,
};

const LAYOUT_META = {
  mail: {
    name: "Mail.app",
    short: "Pill geometry · 32 / 26px · r999",
    toolbarH: "32px · radius 999px",
    compactH: "26px · radius 999px",
    bg: "bg-chrome",
  },
  mailmate: {
    name: "MailMate",
    short: "Compact box · 28 / 24px · r6",
    toolbarH: "28px · radius 6px",
    compactH: "24px · radius 5px",
    bg: "bg-chrome",
  },
  moonmail: {
    name: "Moonmail",
    short: "Rounded square · 30 / 26px · r8",
    toolbarH: "30px · radius 8px",
    compactH: "26px · radius 7px",
    bg: "bg-paper",
  },
};

const PATHS = {
  "panel-left":
    "M3 5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5Z M9 3v18",
  "chevron-up": "m18 15-6-6-6 6",
  "chevron-down": "m6 9 6 6 6-6",
  "square-pen":
    "M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7 M18.375 2.625a1 1 0 0 1 3 3l-9.013 9.014a2 2 0 0 1-.853.505l-2.873.84a.5.5 0 0 1-.62-.62l.84-2.873a2 2 0 0 1 .506-.852z",
  reply: "M9 17 4 12l5-5 M20 18v-2a4 4 0 0 0-4-4H4",
  "reply-all": "M7 17 2 12l5-5 M12 17l-5-5 5-5 M22 18v-2a4 4 0 0 0-4-4H7",
  forward: "m15 17 5-5-5-5 M4 18v-2a4 4 0 0 1 4-4h12",
  archive: "M2 4h20v4H2z M4 8v12a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8 M10 12h4",
  "trash-2":
    "M3 6h18 M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2 M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6 M10 11v6 M14 11v6",
  "folder-open":
    "m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2",
  flag: "M4 15s1-1 4-1 5 2 8 2 4-1 4-1V3s-1 1-4 1-5-2-8-2-4 1-4 1z M4 22v-7",
  "mail-open":
    "M21.2 8.4c.5.38.8.97.8 1.6v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V10a2 2 0 0 1 .8-1.6l8-6a2 2 0 0 1 2.4 0l8 6Z M22 10-8.97 5.7a1.94 1.94 0 0 1-2.06 0L2 10",
  "list-tree":
    "M21 12h-8 M21 6H8 M21 18h-8 M3 6v4c0 1.1.9 2 2 2h3 M3 10v6c0 1.1.9 2 2 2h3",
  "refresh-cw":
    "M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8 M21 3v5h-5 M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16 M8 16H3v5",
  search: "M11 3a8 8 0 1 0 0 16 8 8 0 1 0 0-16Z M21 21l-4.3-4.3",
  bot: "M12 8V4H8 M4 8h16a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2Z M2 14h2 M20 14h2 M15 13v2 M9 13v2",
  bookmark: "m19 21-7-4-7 4V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2v16z",
  image:
    "M3 5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5Z M9 9a2 2 0 1 0 0 4 2 2 0 0 0 0-4Z M21 15l-3.086-3.086a2 2 0 0 0-2.828 0L6 21",
  calendar:
    "M8 2v4 M16 2v4 M3 10h18 M5 4h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2Z",
  "shield-alert":
    "M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z M12 8v4 M12 16h.01",
  "pause-circle":
    "M12 2a10 10 0 1 0 0 20 10 10 0 1 0 0-20Z M10 15V9 M14 15V9",
  x: "M18 6 6 18 M6 6l12 12",
  check: "m5 12 5 5L20 7",
};

function icon(name, extraClass = "") {
  if (name === "stop-big") {
    return `<svg class="ic-stop-big ${extraClass}" viewBox="0 0 24 24" aria-hidden="true"><rect x="3.5" y="3.5" width="17" height="17" rx="3.8"/></svg>`;
  }
  if (name === "stop-big-sq") {
    return `<svg class="ic-stop-big-sq ${extraClass}" viewBox="0 0 24 24" aria-hidden="true"><rect x="3.5" y="3.5" width="17" height="17" rx="3.4"/></svg>`;
  }
  return `<svg class="ic ${extraClass}" viewBox="0 0 24 24" aria-hidden="true"><path d="${PATHS[name]}"/></svg>`;
}

function isSyncing() {
  return state.syncState !== "stopped";
}

function isActive() {
  return state.syncState === "active";
}

/* =========================================================================
   PART 1: Unified Morphing Sync / Stop (Bigger Stop Square, Spinner Hidden)
   ========================================================================= */

function renderMorphSyncButton(layout) {
  const syncing = isSyncing();
  const active = isActive();
  const baseBtn =
    layout === "mail"
      ? "mail-capsule-btn"
      : layout === "mailmate"
        ? "mail-tool-flat"
        : "mail-sq-btn";
  const syncSize = layout === "moonmail" ? "ic-14" : "";
  const stopIcon = layout === "moonmail" ? "stop-big-sq" : "stop-big";
  const action = syncing ? "stop" : "start";
  const tip = syncing
    ? active
      ? "Syncing… Click to Stop Sync"
      : "Background sync live · Click to Stop Sync"
    : "Sync · ⌘R";

  const liveBadge =
    syncing && !active ? `<span class="sync-live-badge"></span>` : "";

  return `<button class="${baseBtn} sync-morph ${syncing ? "is-syncing" : ""}" data-toggle-sync="${action}" title="${tip}">
    <span class="glyph-sync">${icon("refresh-cw", `${syncSize} ${active ? "spin" : ""}`.trim())}</span>
    <span class="glyph-stop">${icon(stopIcon)}</span>
    ${liveBadge}
  </button>`;
}

function renderMainToolbar(layout) {
  const syncBtn = renderMorphSyncButton(layout);
  const saveSearchBtn = layoutButton({
    layout,
    variant: "default",
    label: "Save search",
    iconName: "bookmark",
    demo: "Save search as smart mailbox",
  });

  if (layout === "mail") {
    return `<div class="mm-toolbar mm-toolbar-mail">
      <div class="mm-lights" aria-hidden="true"><i></i><i></i><i></i></div>
      <button class="mail-circle-btn" title="Hide sidebar · ⌥⌘S">${icon("panel-left")}</button>
      <div class="mm-head-mail">
        <strong>All Messages</strong>
        <span>86097 messages · 5897 unread</span>
      </div>
      <div class="mm-spacer"></div>
      <button class="mail-circle-btn" title="Compose · ⌘N">${icon("square-pen")}</button>
      <div class="mail-capsule">
        <button class="mail-capsule-btn" title="Reply">${icon("reply")}</button>
        <span class="mail-capsule-sep"></span>
        <button class="mail-capsule-btn" title="Reply All">${icon("reply-all")}</button>
        <span class="mail-capsule-sep"></span>
        <button class="mail-capsule-btn" title="Forward">${icon("forward")}</button>
      </div>
      <div class="mail-capsule">
        <button class="mail-capsule-btn" title="Archive">${icon("archive")}</button>
        <span class="mail-capsule-sep"></span>
        <button class="mail-capsule-btn" title="Trash">${icon("trash-2")}</button>
        <span class="mail-capsule-sep"></span>
        <button class="mail-capsule-btn" title="Move">${icon("folder-open")}</button>
      </div>
      <div class="mail-capsule">
        <button class="mail-capsule-btn" title="Flag">${icon("flag", "ic-flag")}</button>
        <span class="mail-capsule-sep"></span>
        <button class="mail-capsule-btn" title="Mark unread">${icon("mail-open")}</button>
      </div>
      <div class="mail-capsule">
        <button class="mail-capsule-btn" title="Threaded">${icon("list-tree")}</button>
        <span class="mail-capsule-sep"></span>
        ${syncBtn}
      </div>
      <div class="mail-search-pill">${icon("search", "ic-13")}<span>Search</span></div>
      ${saveSearchBtn}
      <button class="mail-circle-btn is-on" title="Assistant · ⌘J">${icon("bot")}</button>
    </div>`;
  }

  if (layout === "mailmate") {
    return `<div class="mm-toolbar mm-toolbar-mailmate">
      <div class="mm-lights" aria-hidden="true"><i></i><i></i><i></i></div>
      <button class="mail-tool-flat is-on" title="Toggle sidebar · ⌥⌘S">${icon("panel-left")}</button>
      <button class="mail-tool-flat" title="Previous">${icon("chevron-up", "ic-muted")}</button>
      <button class="mail-tool-flat" title="Next">${icon("chevron-down", "ic-muted")}</button>
      <span class="mail-tool-divider"></span>
      <button class="mail-tool-flat" title="Compose · ⌘N">${icon("square-pen")}</button>
      <span class="mail-tool-divider"></span>
      <button class="mail-tool-flat" title="Reply">${icon("reply")}</button>
      <button class="mail-tool-flat" title="Reply All">${icon("reply-all")}</button>
      <button class="mail-tool-flat" title="Forward">${icon("forward")}</button>
      <span class="mail-tool-divider"></span>
      <button class="mail-tool-flat" title="Archive">${icon("archive")}</button>
      <button class="mail-tool-flat" title="Trash">${icon("trash-2")}</button>
      <button class="mail-tool-flat" title="Move">${icon("folder-open")}</button>
      <span class="mail-tool-divider"></span>
      <button class="mail-tool-flat" title="Flag">${icon("flag", "ic-flag")}</button>
      <button class="mail-tool-flat" title="Mark unread">${icon("mail-open")}</button>
      <span class="mail-tool-divider"></span>
      <button class="mail-tool-flat" title="Threaded">${icon("list-tree")}</button>
      ${syncBtn}
      <div class="mm-spacer"></div>
      <div class="mm-head-mailmate">
        <strong>All Messages</strong>
        <span>· 86097 · 5897 unread</span>
      </div>
      <div class="mm-spacer"></div>
      <div class="mail-search-box">${icon("search", "ic-13")}<span>Search messages</span></div>
      ${saveSearchBtn}
      <button class="mail-tool-flat is-on" title="Assistant · ⌘J">${icon("bot")}</button>
    </div>`;
  }

  return `<div class="mm-toolbar mm-toolbar-moonmail">
    <div class="mm-lights" aria-hidden="true"><i></i><i></i><i></i></div>
    <div class="mm-head-moonmail">
      <strong>All Messages</strong>
      <span class="mm-pill-badge">86097 · 5897 unread</span>
    </div>
    <div class="mm-spacer"></div>
    <button class="mail-compose-accent" title="Compose · ⌘N">${icon("square-pen", "ic-14")}<span>Compose</span></button>
    <div class="mail-sq-group">
      <button class="mail-sq-btn" title="Reply">${icon("reply", "ic-14")}</button>
      <button class="mail-sq-btn" title="Reply All">${icon("reply-all", "ic-14")}</button>
      <button class="mail-sq-btn" title="Forward">${icon("forward", "ic-14")}</button>
    </div>
    <div class="mail-sq-group">
      <button class="mail-sq-btn" title="Archive">${icon("archive", "ic-14")}</button>
      <button class="mail-sq-btn" title="Trash">${icon("trash-2", "ic-14")}</button>
      <button class="mail-sq-btn" title="Move">${icon("folder-open", "ic-14")}</button>
    </div>
    <div class="mail-sq-group">
      <button class="mail-sq-btn" title="Flag">${icon("flag", "ic-14 ic-flag")}</button>
      <button class="mail-sq-btn" title="Mark unread">${icon("mail-open", "ic-14")}</button>
      <button class="mail-sq-btn" title="Threaded">${icon("list-tree", "ic-14")}</button>
      ${syncBtn}
    </div>
    <div class="mail-search-sq">${icon("search", "ic-13")}<span>Search</span></div>
    ${saveSearchBtn}
    <button class="mail-sq-btn is-on" title="Assistant · ⌘J">${icon("bot", "ic-14")}</button>
  </div>`;
}

function renderSyncCloseups() {
  const layouts = ["mail", "mailmate", "moonmail"];
  const notes = {
    mail: "Inside the 32px capsule: 18px solid rounded Stop square replaces the spinning wheel on hover.",
    mailmate:
      "Inside the 30×28 flat slot: 18px coral-red Stop square fills the hover cell cleanly.",
    moonmail:
      "Inside the 30px rounded-8 group: 16px rounded Stop square matches the crisp geometric key.",
  };

  return layouts
    .map((l) => {
      const meta = LAYOUT_META[l];
      const specimen =
        l === "mail"
          ? `<div class="mail-capsule">
              <button class="mail-capsule-btn" title="Threaded">${icon("list-tree")}</button>
              <span class="mail-capsule-sep"></span>
              ${renderMorphSyncButton("mail")}
            </div>`
          : l === "mailmate"
            ? `<button class="mail-tool-flat" title="Threaded">${icon("list-tree")}</button>
               ${renderMorphSyncButton("mailmate")}`
            : `<div class="mail-sq-group">
                <button class="mail-sq-btn" title="Threaded">${icon("list-tree", "ic-14")}</button>
                ${renderMorphSyncButton("moonmail")}
              </div>`;

      return `<div class="matrix-cell ${state.layout === l ? "is-selected" : ""}" data-select-layout="${l}">
        <div class="matrix-cell-head">
          <strong>${meta.name}</strong>
          <span>${isSyncing() ? "Hover to see big Stop square" : "Stopped — click to sync"}</span>
        </div>
        <div class="matrix-specimen ${meta.bg}">
          ${specimen}
        </div>
        <div class="matrix-note">${notes[l]}</div>
      </div>`;
    })
    .join("");
}

/* =========================================================================
   PART 2: Layout-Matched Standard Button System (Style 03)
   ========================================================================= */

function layoutButton({
  layout,
  variant = "default",
  label,
  iconName = "",
  compact = false,
  disabled = false,
  chip = "",
  chipDanger = false,
  demo = "",
}) {
  const cls = [
    "mm-btn",
    `l-${layout}`,
    `v-${variant}`,
    compact ? "compact" : "",
  ]
    .filter(Boolean)
    .join(" ");

  const ic = iconName ? icon(iconName, compact ? "ic-12" : "ic-13") : "";
  const trailing = chip
    ? `<span class="mm-btn-chip ${chipDanger ? "chip-danger" : ""}">${chip}</span>`
    : "";

  return `<button type="button" class="${cls}" ${disabled ? "disabled" : ""} ${demo ? `data-demo="${demo}"` : ""}>
    ${ic}
    <span>${label}</span>
    ${trailing}
  </button>`;
}

function renderPalette(layout) {
  const meta = LAYOUT_META[layout];
  return `
    <div class="palette-box">
      <div class="palette-box-head">
        <strong>Toolbar scale · ${meta.name}</strong>
        <span>${meta.toolbarH}</span>
      </div>
      <div class="palette-row ${meta.bg}">
        ${layoutButton({ layout, variant: "primary", label: "Resume sync", iconName: "refresh-cw", demo: "Resume sync" })}
        ${layoutButton({ layout, variant: "default", label: "Save search", iconName: "bookmark", demo: "Save search" })}
        ${layoutButton({ layout, variant: "accent-soft", label: "Load images", iconName: "image", demo: "Load images" })}
        ${layoutButton({ layout, variant: "danger", label: "Delete permanently", iconName: "trash-2", demo: "Delete permanently" })}
        ${layoutButton({ layout, variant: "ghost", label: "Cancel", demo: "Cancel" })}
        ${layoutButton({ layout, variant: "default", label: "Disabled", disabled: true })}
      </div>
    </div>

    <div class="palette-box">
      <div class="palette-box-head">
        <strong>Inline / Banner scale · ${meta.name}</strong>
        <span>${meta.compactH}</span>
      </div>
      <div class="palette-row ${meta.bg}">
        ${layoutButton({ layout, variant: "primary", compact: true, label: "Unsubscribe", demo: "Unsubscribe" })}
        ${layoutButton({ layout, variant: "default", compact: true, label: "Save .eml…", demo: "Save .eml" })}
        ${layoutButton({ layout, variant: "status", compact: true, label: "Selected", chip: "4", demo: "4 selected" })}
        ${layoutButton({ layout, variant: "danger", compact: true, label: "Remove", demo: "Remove" })}
        ${layoutButton({ layout, variant: "ghost", compact: true, label: "Raw", demo: "Raw" })}
        ${layoutButton({ layout, variant: "ghost", compact: true, label: "Source", demo: "Source" })}
      </div>
    </div>
  `;
}

function renderRealFlows(layout) {
  const barSurface = layout === "moonmail" ? "bar-paper" : "bar-chrome";
  return `
    <div class="flow-card">
      <div class="flow-label">
        <span>Paused sync alert banner</span>
        <span>main.luau · sync paused</span>
      </div>
      <div class="flow-bar ${barSurface}">
        <div class="flow-copy">
          ${icon("pause-circle", "ic-14 ic-muted")}
          <span>Automatic sync is paused</span>
        </div>
        <div class="flow-actions">
          ${layoutButton({ layout, variant: "primary", compact: true, label: "Resume sync", iconName: "refresh-cw", demo: "Resume sync" })}
          ${layoutButton({ layout, variant: "ghost", compact: true, label: "Dismiss", demo: "Dismiss" })}
        </div>
      </div>
    </div>

    <div class="flow-card">
      <div class="flow-label">
        <span>Multi-message selection bar</span>
        <span>main.luau · bulk actions</span>
      </div>
      <div class="flow-bar ${barSurface}">
        <div class="flow-copy">
          <b>4 messages selected</b>
        </div>
        <div class="flow-actions">
          ${layoutButton({ layout, variant: "default", compact: true, label: "Archive", iconName: "archive", demo: "Archive 4 messages" })}
          ${layoutButton({ layout, variant: "default", compact: true, label: "Mark read", iconName: "check", demo: "Mark read" })}
          ${layoutButton({ layout, variant: "danger", compact: true, label: "Trash", iconName: "trash-2", demo: "Trash 4 messages" })}
          ${layoutButton({ layout, variant: "ghost", compact: true, label: "Clear", demo: "Clear selection" })}
        </div>
      </div>
    </div>

    <div class="flow-card">
      <div class="flow-label">
        <span>Reader notice · Remote images &amp; iMIP invite</span>
        <span>main.luau · message reader</span>
      </div>
      <div class="flow-bar bar-notice">
        <div class="flow-copy">
          ${icon("image", "ic-14 ic-muted")}
          <span>Remote images blocked for privacy</span>
        </div>
        <div class="flow-actions">
          ${layoutButton({ layout, variant: "accent-soft", compact: true, label: "Load images", demo: "Load remote images" })}
          ${layoutButton({ layout, variant: "default", compact: true, label: "Email acceptance", iconName: "calendar", demo: "Email acceptance" })}
        </div>
      </div>
    </div>

    <div class="flow-card">
      <div class="flow-label">
        <span>Destructive confirmation · Unsubscribe / Expunge</span>
        <span>main.luau · confirmation flow</span>
      </div>
      <div class="flow-bar bar-danger">
        <div class="flow-copy">
          ${icon("shield-alert", "ic-14")}
          <span>Permanently delete 12 messages?</span>
        </div>
        <div class="flow-actions">
          ${layoutButton({ layout, variant: "ghost", compact: true, label: "Cancel", demo: "Cancel deletion" })}
          ${layoutButton({ layout, variant: "danger", compact: true, label: "Confirm deletion", iconName: "trash-2", demo: "Confirm permanent deletion" })}
        </div>
      </div>
    </div>
  `;
}

function renderButtonLayoutMatrix() {
  const layouts = ["mail", "mailmate", "moonmail"];
  const descriptions = {
    mail: "Full pill capsules (999px) matching Mail.app’s circular buttons and pill search bar.",
    mailmate:
      "Crisp 6px boxes matching MailMate’s compact 28px toolbar and bordered search field.",
    moonmail:
      "Clean 8px rounded squares matching Moonmail’s Compose button and square tool groups.",
  };

  return layouts
    .map((l) => {
      const meta = LAYOUT_META[l];
      return `<div class="matrix-cell ${state.layout === l ? "is-selected" : ""}" data-select-layout="${l}">
        <div class="matrix-cell-head">
          <strong>${meta.name}</strong>
          <span>${meta.toolbarH}</span>
        </div>
        <div class="matrix-specimen ${meta.bg}">
          ${layoutButton({ layout: l, variant: "primary", label: "Resume", iconName: "refresh-cw", demo: `${meta.name} primary` })}
          ${layoutButton({ layout: l, variant: "default", label: "Save", demo: `${meta.name} default` })}
          ${layoutButton({ layout: l, variant: "danger", label: "Delete", demo: `${meta.name} danger` })}
        </div>
        <div class="matrix-note">${descriptions[l]}</div>
      </div>`;
    })
    .join("");
}

function renderAll() {
  document.body.classList.toggle("force-hover", state.forceHover);

  document.getElementById("sync-toolbar-stage").innerHTML = `
    ${renderMainToolbar(state.layout)}
    <div class="window-peek" aria-hidden="true">
      <span>From</span>
      <span class="col-subject">Subject</span>
      <span>Date ⌃</span>
    </div>
  `;

  document.getElementById("sync-closeup-matrix").innerHTML =
    renderSyncCloseups();

  document.getElementById("button-palette-stage").innerHTML = renderPalette(
    state.layout,
  );
  document.getElementById("flows-layout-label").textContent =
    `${LAYOUT_META[state.layout].name} · ${LAYOUT_META[state.layout].short}`;
  document.getElementById("real-flows-stage").innerHTML = renderRealFlows(
    state.layout,
  );
  document.getElementById("button-layout-matrix").innerHTML =
    renderButtonLayoutMatrix();

  bindDynamicHandlers();
}

let noticeTimer;
function notify(message) {
  const el = document.getElementById("notice");
  el.textContent = message;
  el.classList.add("visible");
  clearTimeout(noticeTimer);
  noticeTimer = setTimeout(() => el.classList.remove("visible"), 4500);
}

function updateSegmentedUI() {
  document.querySelectorAll("[data-layout]").forEach((btn) => {
    btn.setAttribute(
      "aria-selected",
      String(btn.dataset.layout === state.layout),
    );
  });
  document.querySelectorAll("[data-sync-state]").forEach((btn) => {
    btn.setAttribute(
      "aria-selected",
      String(btn.dataset.syncState === state.syncState),
    );
  });
}

function bindDynamicHandlers() {
  document.querySelectorAll("[data-toggle-sync]").forEach((btn) => {
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      if (btn.dataset.toggleSync === "stop") {
        state.syncState = "stopped";
        notify("Stopped sync — click Sync to resume.");
      } else {
        state.syncState = "active";
        notify("Syncing started — hover the Sync icon to see the Stop square.");
      }
      updateSegmentedUI();
      renderAll();
    });
  });

  document.querySelectorAll("[data-select-layout]").forEach((cell) => {
    cell.addEventListener("click", () => {
      const next = cell.dataset.selectLayout;
      if (next !== state.layout) {
        state.layout = next;
        updateSegmentedUI();
        renderAll();
      }
    });
  });

  document.querySelectorAll("[data-demo]").forEach((btn) => {
    btn.addEventListener("click", (e) => {
      e.stopPropagation();
      notify(`${btn.dataset.demo} (${LAYOUT_META[state.layout].name} button style)`);
    });
  });
}

document.querySelectorAll("[data-layout]").forEach((btn) => {
  btn.addEventListener("click", () => {
    state.layout = btn.dataset.layout;
    updateSegmentedUI();
    renderAll();
  });
});

document.querySelectorAll("[data-sync-state]").forEach((btn) => {
  btn.addEventListener("click", () => {
    state.syncState = btn.dataset.syncState;
    updateSegmentedUI();
    renderAll();
  });
});

document.getElementById("force-hover").addEventListener("change", (e) => {
  state.forceHover = e.target.checked;
  renderAll();
});

const themeBtn = document.getElementById("theme");
themeBtn.addEventListener("click", () => {
  const dark = document.body.classList.toggle("dark");
  themeBtn.textContent = dark ? "Light appearance" : "Dark appearance";
});

document.getElementById("approve").addEventListener("click", async () => {
  const summary =
    "Approved Rev 02: Unified Sync/Stop (big hover stop square, hides spinner) + layout-matched standard buttons (style 03).";
  const data = {
    sync_control: "unified-morph-big-stop",
    standard_buttons: "layout-matched-03",
    previewed_layout: state.layout,
    appearance: document.body.classList.contains("dark") ? "dark" : "light",
  };
  if (window.herdr?.send) {
    window.herdr.send(summary, data);
    notify("Approval ready in the notes panel — press Send to agent.");
  } else {
    try {
      await navigator.clipboard.writeText(summary);
      notify("Approval copied. Paste it into the conversation.");
    } catch {
      notify(summary);
    }
  }
});

renderAll();
