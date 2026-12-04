const $ = (selector, root = document) => root.querySelector(selector);
const $$ = (selector, root = document) => Array.from(root.querySelectorAll(selector));

const invoke = window.__TAURI__?.core?.invoke || window.__TAURI__?.invoke;
const i18n = window.SaveSyncI18n;
const t = (text, params) => (i18n ? i18n.t(text, params) : text);
const translateDom = (root = document.body) => {
  if (i18n) i18n.translateDom(root);
};

const dirPickerState = {
  current: "",
  parent: null,
  target: null,
  mode: "folder",
  directories: [],
  files: [],
  selectedFile: null,
  token: 0,
};

const state = {
  status: null,
  games: [],
  custom: [],
  history: [],
  selectedGame: null,
  preview: null,
  details: null,
  view: "dashboard",
};

function parseLines(value) {
  return String(value || "")
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
}

function esc(value) {
  return String(value ?? "")
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&#39;");
}

function shortId(id) {
  const text = String(id || "");
  return text.length > 8 ? `${text.slice(0, 8)}…` : text;
}

function fmtBytes(bytes) {
  const n = Number(bytes || 0);
  if (n < 1024) return `${n} B`;
  const units = ["KiB", "MiB", "GiB", "TiB"];
  let value = n;
  let unit = -1;
  do {
    value /= 1024;
    unit += 1;
  } while (value >= 1024 && unit < units.length - 1);
  return `${value.toFixed(value >= 10 ? 0 : 1)} ${units[unit]}`;
}

function fmtDate(value) {
  if (!value) return "—";
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString();
}

let toastTimer = null;
function toast(message, type = "info") {
  const el = $("#toast");
  el.textContent = t(message);
  el.className = `toast ${type}`;
  el.classList.remove("hidden");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => el.classList.add("hidden"), type === "error" ? 7000 : 4200);
}

let busyDepth = 0;
function setBusy(on, text = "Working…") {
  busyDepth += on ? 1 : -1;
  if (busyDepth < 0) busyDepth = 0;
  $("#busy-text").textContent = t(text);
  $("#busy").classList.toggle("hidden", busyDepth === 0);
}

async function api(command, args = {}, busyText = "Working…") {
  if (!invoke) throw new Error("Tauri bridge unavailable");
  setBusy(true, busyText);
  try {
    return await invoke(command, args);
  } catch (error) {
    toast(String(error), "error");
    throw error;
  } finally {
    setBusy(false);
  }
}

function showView(view) {
  state.view = view;
  $$(".nav-item").forEach((item) => item.classList.toggle("active", item.dataset.view === view));
  $$(".view").forEach((el) => el.classList.toggle("hidden", el.id !== `view-${view}`));
  const titles = {
    dashboard: ["Overview", "Connection, quick actions and sync status."],
    games: ["Games", "Inspect save paths and add custom games."],
    history: ["History", "Preview, diff and restore historical snapshots."],
    settings: ["Settings", "Connection, sync behavior, storage and session."],
  };
  const [title, sub] = titles[view] || ["SaveSync", ""];
  $("#page-title").textContent = t(title);
  $("#page-sub").textContent = t(sub);
  if (view === "games") renderGames();
  if (view === "settings") loadRoots();
  translateDom();
}

async function loadStatus() {
  state.status = await api("app_status", {}, "Loading status…");
  renderStatus();
  fillSettings();
  if (!state.status.manifest_present) {
    toast("Manifest not downloaded yet. Open Settings and update it.", "error");
  }
  if (!state.status.has_crypto) {
    showView("settings");
    toast("Configure this device first (Init account or Login).", "error");
  } else if (!state.status.unlocked) {
    showView("settings");
    toast("SaveSync is locked. Enter the sync passphrase and press Unlock.", "error");
  }
}

function renderNextStep() {
  const status = state.status;
  if (!status) return;
  const title = $("#next-step-title");
  const text = $("#next-step-text");
  const actions = $("#next-step-actions");
  let next;
  if (!status.configured || !status.has_crypto) {
    next = {
      title: "Connect this device",
      text: "Add the server URL, your account and a sync passphrase. Use Init account only for the first device.",
      actions: [{ label: "Open connection", action: "open-settings", primary: true }],
    };
  } else if (!status.logged_in) {
    next = {
      title: "Sign in",
      text: "This device has encryption keys, but it is not signed in to the server.",
      actions: [{ label: "Open connection", action: "open-settings", primary: true }],
    };
  } else if (!status.unlocked) {
    next = {
      title: "Unlock SaveSync",
      text: "Enter the sync passphrase to decrypt local state. It is not your account password.",
      actions: [{ label: "Unlock", action: "open-settings", primary: true }],
    };
  } else if (!status.manifest_present) {
    next = {
      title: "Download the game manifest",
      text: "The manifest provides save paths for thousands of games.",
      actions: [{ label: "Update manifest", action: "manifest-update", primary: true }],
    };
  } else {
    next = {
      title: "Ready to sync",
      text: "Scan for installed games, then back up or sync. History stays available for restore.",
      actions: [
        { label: "Scan games", action: "scan" },
        { label: "Sync all", action: "sync-all", primary: true },
      ],
    };
  }
  title.textContent = t(next.title);
  text.textContent = t(next.text);
  actions.innerHTML = next.actions
    .map(
      (item) =>
        `<button class="btn ${item.primary ? "primary" : ""}" data-action="${esc(item.action)}">${esc(t(item.label))}</button>`
    )
    .join("");
}

function renderStatus() {
  const status = state.status;
  if (!status) return;
  renderNextStep();
  const server = $("#stat-server");
  server.textContent = status.server || "not configured";
  server.className = `card-value ${status.configured ? "ok" : "warn"}`;
  const account = $("#stat-account");
  account.textContent = status.username || "not signed in";
  account.className = `card-value ${status.logged_in ? "ok" : "warn"}`;
  const device = $("#stat-device");
  device.textContent = status.device_name || status.device_id;
  device.title = status.device_id;
  device.className = "card-value";
  const manifest = $("#stat-manifest");
  manifest.textContent = status.manifest_present ? "downloaded" : "missing";
  manifest.className = `card-value ${status.manifest_present ? "ok" : "bad"}`;
  $("#device-line").textContent = `${status.device_name} · ${status.unlocked ? "unlocked" : "locked"}`;
  $("#lock-btn").disabled = !status.unlocked;
  $("#logout-btn").disabled = !status.logged_in;
  translateDom();
}

function fillSettings() {
  const status = state.status;
  $("#server-url").value = status?.server || localStorage.getItem("savesync.server") || "";
  $("#username").value = status?.username || localStorage.getItem("savesync.username") || "";
  $("#device-name").value = status?.device_name || "";
  $("#manifest-url").placeholder =
    localStorage.getItem("savesync.manifestUrl") || "https://raw.githubusercontent.com/mtkennerly/ludusavi-manifest/refs/heads/data/data/manifest.yaml";
  $("#paths-info").textContent = [
    `config:   ${status?.config_path || ""}`,
    `manifest: ${status?.manifest_dir || ""}`,
    `device:   ${status?.device_id || ""}`,
  ].join("\n");
  $("#manifest-info").textContent = status?.manifest_present
    ? `Manifest directory: ${status.manifest_dir}`
    : "No primary manifest downloaded yet.";
  $("#auto-sync-exit").checked = !!status?.auto_sync_on_exit;
  $("#auto-sync-enabled").checked = !!status?.auto_sync_enabled;
  $("#auto-upload-playing").checked = !!status?.auto_upload_while_playing;
  $("#process-poll-secs").value = status?.process_poll_secs ?? 15;
  $("#save-poll-secs").value = status?.save_poll_secs ?? 60;
  $("#save-stable-polls").value = status?.save_stable_polls ?? 2;
  translateDom($("#view-settings"));
}

function gameRows(games, withStore = true) {
  const search = ($("#game-search").value || "").toLowerCase();
  const filtered = games.filter((game) => game.name.toLowerCase().includes(search) || game.key.includes(search));
  if (!filtered.length) {
    return `<tr><td colspan="${withStore ? 5 : 4}" class="muted">No games detected. Press Scan.</td></tr>`;
  }
  return filtered
    .map(
      (game) => `<tr>
        <td><div class="game-name">${esc(game.name)}</div><div class="muted small mono">${esc(game.key)}</div></td>
        <td>${game.files}</td>
        <td>${fmtBytes(game.bytes)}</td>
        ${withStore ? `<td>${game.store ? `<span class="badge">${esc(game.store)}</span>` : `<span class="muted">—</span>`}</td>` : ""}
        <td class="right">
          <button class="btn small" data-action="backup" data-game="${esc(game.name)}">Backup</button>
          <button class="btn small" data-action="sync-game" data-game="${esc(game.name)}">Sync</button>
          <button class="btn small" data-action="history" data-game="${esc(game.name)}">History</button>
          <button class="btn small ghost" data-action="details" data-game="${esc(game.name)}">Details</button>
        </td>
      </tr>`
    )
    .join("");
}

function renderGames() {
  if ($("#games-body")) $("#games-body").innerHTML = gameRows(state.games, true);
  $("#games-body-2").innerHTML = gameRows(state.games, false);
  renderHistoryGameOptions();
  translateDom();
}

function renderHistoryGameOptions() {
  const select = $("#history-game");
  const current = select.value || state.selectedGame;
  const names = state.games.map((game) => game.name);
  select.innerHTML = names.length
    ? names.map((name) => `<option value="${esc(name)}">${esc(name)}</option>`).join("")
    : `<option value="">No games loaded</option>`;
  if (current && names.includes(current)) select.value = current;
}

async function scanGames() {
  state.games = await api("scan_games", {}, "Scanning saves…");
  renderGames();
  toast(t("Detected {count} installed game(s).", { count: state.games.length }), "ok");
}

async function syncAll() {
  const reports = await api("sync_all", {}, "Syncing all games…");
  const failed = reports.filter((report) => (report.message || "").startsWith("error:"));
  const summary = reports
    .map((report) => `${report.game_name}: ${report.action}${report.message ? ` — ${report.message}` : ""}`)
    .join("\n");
  toast(summary || "Nothing to sync.", failed.length ? "error" : "ok");
  await scanGames().catch(() => {});
}

async function backupGame(game) {
  const report = await api("backup_game", { game }, `Backing up ${game}…`);
  toast(`Uploaded ${report.files} object(s), ${fmtBytes(report.bytes)} (${shortId(report.snapshot_id)}).`, "ok");
}

async function syncGame(game) {
  const report = await api("sync_game", { game }, `Syncing ${game}…`);
  toast(`${report.game_name}: ${report.action} — ${report.message}`, "ok");
  await scanGames().catch(() => {});
}

function renderPolicyForm(details) {
  const policy = details.policy || {};
  const portability = policy.portability || "universal";
  const options = ["universal", "same_account", "same_machine", "manual"]
    .map((value) => `<option value="${value}" ${portability === value ? "selected" : ""}>${value}</option>`)
    .join("");
  const tri = (value) =>
    ["inherit", "true", "false"]
      .map(
        (option) =>
          `<option value="${option}" ${
            (value == null && option === "inherit") ||
            (value === true && option === "true") ||
            (value === false && option === "false")
              ? "selected"
              : ""
          }>${option === "inherit" ? "inherit" : option === "true" ? "enabled" : "disabled"}</option>`
      )
      .join("");
  return `<div class="policy-form">
    <h3>Edit policy</h3>
    <div class="form-grid">
      <label>Process names — one per line
        <textarea id="policy-processes" class="input" rows="3" placeholder="MyGame.exe">${esc((policy.processes || []).join("\n"))}</textarea>
      </label>
      <label>Portability
        <select id="policy-portability" class="input">${options}</select>
      </label>
      <label class="span-2">Excluded manifest templates — one per line
        <textarea id="policy-excludes" class="input" rows="3" placeholder="&lt;base&gt;/Saves">${esc((policy.exclude_templates || []).join("\n"))}</textarea>
      </label>
      <label>Auto-sync
        <select id="policy-auto-sync" class="input">${tri(policy.auto_sync)}</select>
      </label>
      <label>Upload while playing
        <select id="policy-upload-playing" class="input">${tri(policy.auto_upload_while_playing)}</select>
      </label>
      <label>Save compare (seconds)
        <input id="policy-save-poll" class="input" type="number" min="10" max="86400" value="${policy.save_poll_secs ?? ""}" placeholder="inherit" />
      </label>
      <label class="checkbox"><input id="policy-include-config" type="checkbox" ${policy.include_config === true ? "checked" : ""}/> include config files</label>
      <label class="checkbox"><input id="policy-include-states" type="checkbox" ${policy.include_save_states === true ? "checked" : ""}/> include save states</label>
      <label class="checkbox"><input id="policy-disabled" type="checkbox" ${policy.disabled ? "checked" : ""}/> disable sync for this game</label>
      <div class="form-actions"><button class="btn primary" data-action="save-policy">Save policy</button></div>
    </div>
  </div>`;
}

async function loadGameDetails(game) {
  const details = await api("game_details", { game }, "Inspecting game…");
  state.details = details;
  const policy = details.policy || {};
  const paths = details.paths.length
    ? `<ul>${details.paths.map((path) => `<li><code>${esc(path)}</code></li>`).join("")}</ul>`
    : `<div class="muted">No manifest paths.</div>`;
  const files = details.files.length
    ? `<ul>${details.files
        .slice(0, 80)
        .map((file) => `<li><code>${esc(file.abs_path)}</code><div class="muted small">${esc(file.relative)}</div></li>`)
        .join("")}</ul>`
    : `<div class="muted">No files resolved.</div>`;
  $("#game-details").innerHTML = `
    <h3>${esc(details.name)} <span class="badge">${details.installed ? "installed" : "not found"}</span>
      ${details.custom ? `<span class="badge save">custom</span>` : ""}</h3>
    <div class="muted small mono">${esc(details.key)}</div>
    <h3>Manifest paths</h3>${paths}
    <h3>Resolved files</h3>${files}
    <h3>${t("Current policy")}</h3>
    <div class="muted small">${t("Portability")}: ${esc(policy.portability || "universal")} · ${t("Disabled")}: ${policy.disabled ? t("yes") : t("no")}
    ${policy.processes?.length ? `<br>${t("Processes")}: ${policy.processes.map(esc).join(", ")}` : ""}
    ${policy.exclude_templates?.length ? `<br>${t("Excluded")}: ${policy.exclude_templates.map(esc).join(", ")}` : ""}</div>
    ${details.warnings.length ? `<h3>Warnings</h3><ul>${details.warnings.map((w) => `<li>${esc(w)}</li>`).join("")}</ul>` : ""}
    ${renderPolicyForm(details)}
  `;
  translateDom($("#game-details"));
}

async function savePolicy() {
  if (!state.details) return;
  const details = state.details;
  const triValue = (selector) => {
    const value = $(selector).value;
    return value === "inherit" ? null : value === "true";
  };
  const poll = $("#policy-save-poll").value.trim();
  await api(
    "save_game_policy",
    {
      game: details.name,
      processes: parseLines($("#policy-processes").value),
      portability: $("#policy-portability").value,
      include_config: $("#policy-include-config").checked,
      include_save_states: $("#policy-include-states").checked,
      exclude_templates: parseLines($("#policy-excludes").value),
      disabled: $("#policy-disabled").checked,
      auto_sync: triValue("#policy-auto-sync"),
      auto_upload_while_playing: triValue("#policy-upload-playing"),
      save_poll_secs: poll ? Number(poll) : null,
    },
    "Saving policy…"
  );
  toast("Per-game policy saved.", "ok");
  await loadGameDetails(details.name);
}

async function saveAutoSyncSettings() {
  const processPoll = Number($("#process-poll-secs").value) || 15;
  const savePoll = Number($("#save-poll-secs").value) || 60;
  const stablePolls = Number($("#save-stable-polls").value) || 2;
  await api(
    "set_auto_sync_settings",
    {
      enabled: $("#auto-sync-enabled").checked,
      on_exit: $("#auto-sync-exit").checked,
      while_playing: $("#auto-upload-playing").checked,
      process_poll_secs: processPoll,
      save_poll_secs: savePoll,
      stable_polls: stablePolls,
    },
    "Saving auto-sync settings…"
  );
  toast("Auto-sync settings saved.", "ok");
  await loadStatus();
}

async function loadHistory() {
  const game = $("#history-game").value || state.selectedGame;
  if (!game) {
    toast("Select a game first.", "error");
    return;
  }
  state.selectedGame = game;
  state.preview = null;
  $("#preview-actions").classList.add("hidden");
  $("#preview-result").textContent = "Preview a snapshot from the history table.";
  state.history = await api("history", { game, limit: 50, details: true }, `Loading history for ${game}…`);
  renderHistory();
}

function renderHistory() {
  if (!state.history.length) {
    $("#history-body").innerHTML = `<tr><td colspan="7" class="muted">No snapshots.</td></tr>`;
    $("#branches-list").textContent = "No conflict branches.";
    translateDom();
    return;
  }
  $("#history-body").innerHTML = state.history
    .map((entry) => {
      const meta = entry.meta;
      const marker = meta.is_head
        ? `<span class="badge head">head</span>`
        : meta.conflict
        ? `<span class="badge branch">branch</span>`
        : meta.pinned
        ? `<span class="badge head">pinned</span>`
        : `<span class="muted">—</span>`;
      return `<tr>
        <td>#${meta.seq}</td>
        <td class="mono" title="${esc(meta.id)}">${esc(shortId(meta.id))} ${marker}<div class="muted small">${esc(meta.note || "")}</div></td>
        <td>${esc(fmtDate(meta.created_at))}</td>
        <td class="mono" title="${esc(meta.device_id)}">${esc(shortId(meta.device_id))}</td>
        <td>${entry.files ?? "—"}</td>
        <td>${entry.bytes != null ? fmtBytes(entry.bytes) : "—"}</td>
        <td class="right">
          <button class="btn small" data-action="preview" data-game="${esc(state.selectedGame)}" data-snapshot="${esc(meta.id)}">Preview</button>
          <button class="btn small ghost" data-action="set-head" data-game="${esc(state.selectedGame)}" data-snapshot="${esc(meta.id)}">Set head</button>
          <button class="btn small ghost" data-action="pin-snapshot" data-game="${esc(state.selectedGame)}" data-snapshot="${esc(meta.id)}" data-pinned="${meta.pinned ? "false" : "true"}">${meta.pinned ? "Unpin" : "Pin"}</button>
        </td>
      </tr>`;
    })
    .join("");
  renderBranches();
  translateDom();
}

function renderBranches() {
  const branches = state.history.filter((entry) => entry.meta.conflict && !entry.meta.is_head);
  const list = $("#branches-list");
  if (!branches.length) {
    list.textContent = "No conflict branches.";
    return;
  }
  list.innerHTML = branches
    .map((entry) => {
      const meta = entry.meta;
      return `<div class="branch-item">
        <div>
          <div><strong>${esc(shortId(meta.id))}</strong> <span class="badge branch">branch</span> <span class="muted small">${esc(fmtDate(meta.created_at))} · ${t("device")} ${esc(shortId(meta.device_id))}</span></div>
          <div class="muted small">${entry.files ?? "?"} ${t("file(s)")} · ${entry.bytes != null ? fmtBytes(entry.bytes) : "?"}${meta.note ? ` · ${esc(meta.note)}` : ""}</div>
        </div>
        <div class="row gap">
          <button class="btn small" data-action="preview" data-game="${esc(state.selectedGame)}" data-snapshot="${esc(meta.id)}">Preview</button>
          <button class="btn small primary" data-action="adopt-branch" data-game="${esc(state.selectedGame)}" data-snapshot="${esc(meta.id)}">Adopt as head</button>
        </div>
      </div>`;
    })
    .join("");
  translateDom(list);
}

async function adoptBranch(game, snapshot) {
  if (!confirm(t("Adopt branch {snapshot} as the remote head for {game}?", { snapshot: shortId(snapshot), game }))) return;
  const meta = await api("set_head", { game, snapshot }, "Adopting branch…");
  toast(`Adopted branch #${meta.seq} (${shortId(meta.id)}).`, "ok");
  await loadHistory().catch(() => {});
}

async function pinSnapshot(game, snapshot, pinned) {
  await api("pin_snapshot", { game, snapshot, pinned }, pinned ? "Pinning snapshot…" : "Unpinning snapshot…");
  toast(pinned ? "Snapshot pinned (retention/prune keeps it)." : "Snapshot unpinned.", "ok");
  await loadHistory().catch(() => {});
}

async function previewRestore(game, snapshot) {
  state.preview = await api("preview_restore", { game, snapshot }, "Building restore preview…");
  const preview = state.preview;
  const rows = preview.files
    .slice(0, 120)
    .map((file) => {
      const symbol = file.action === "create" ? "+" : file.action === "overwrite" ? "!" : "=";
      return `<li><code>${symbol}</code> <span class="badge">${esc(file.action)}</span> <code>${esc(file.target)}</code> <span class="muted small">${fmtBytes(file.size)}</span></li>`;
    })
    .join("");
  $("#preview-result").innerHTML = `
    <h3>${t("Snapshot")} ${esc(shortId(preview.snapshot_id))} · ${esc(fmtDate(preview.snapshot_created_at))}</h3>
    <div class="muted small">${t("create")}/${t("overwrite")}/${t("unchanged")}: ${preview.files.filter((f) => f.action === "create").length}/${preview.files.filter((f) => f.action === "overwrite").length}/${preview.files.filter((f) => f.action === "unchanged").length} · ${fmtBytes(preview.bytes)}</div>
    ${preview.files.length > 120 ? `<div class="muted small">Showing first 120 files.</div>` : ""}
    <ul>${rows}</ul>
    ${preview.dirs ? `<div class="muted small">directories: ${preview.dirs}</div>` : ""}
    ${preview.registry ? `<div class="muted small">registry keys: ${preview.registry}</div>` : ""}
    ${preview.warnings.length ? `<h3>Warnings</h3><ul>${preview.warnings.map((w) => `<li>${esc(w)}</li>`).join("")}</ul>` : ""}
    ${preview.unmapped.length ? `<h3>Unmapped</h3><ul>${preview.unmapped.map((w) => `<li>${esc(w)}</li>`).join("")}</ul>` : ""}
  `;
  $("#preview-actions").classList.remove("hidden");
  translateDom($("#preview-result"));
}

async function confirmRestore() {
  if (!state.preview) return;
  const game = state.selectedGame;
  const snapshot = state.preview.snapshot_id;
  if (!confirm(t("Restore {game} from {snapshot}? Existing files are backed up first.", { game, snapshot: shortId(snapshot) }))) return;
  const report = await api("restore_game", { game, snapshot, backup: true }, `Restoring ${game}…`);
  toast(`Restored ${report.files_written} file(s), ${fmtBytes(report.bytes)}.${report.backup_dir ? ` Backup: ${report.backup_dir}` : ""}`, "ok");
  state.preview = null;
  $("#preview-actions").classList.add("hidden");
  await loadHistory().catch(() => {});
  await scanGames().catch(() => {});
}

async function setHead(game, snapshot) {
  if (!confirm(t("Move the remote head of {game} to {snapshot}?", { game, snapshot: shortId(snapshot) }))) return;
  const meta = await api("set_head", { game, snapshot }, "Updating remote head…");
  toast(`Remote head is now #${meta.seq} (${shortId(meta.id)}).`, "ok");
  await loadHistory().catch(() => {});
}

async function runDiff() {
  const game = $("#history-game").value || state.selectedGame;
  const from = $("#diff-from").value.trim();
  const to = $("#diff-to").value.trim();
  if (!game || !from) {
    toast("Choose a game and enter the 'from' snapshot id.", "error");
    return;
  }
  const diff = await api("diff", { game, from, to: to || null }, "Comparing snapshots…");
  const counts = { added: 0, removed: 0, modified: 0, unchanged: 0 };
  const rows = diff.files.map((entry) => {
    counts[entry.kind] = (counts[entry.kind] || 0) + 1;
    if (entry.kind === "unchanged") return "";
    const symbol = entry.kind === "added" ? "+" : entry.kind === "removed" ? "-" : "~";
    const size =
      entry.kind === "added"
        ? fmtBytes(entry.new_size)
        : entry.kind === "removed"
        ? fmtBytes(entry.old_size)
        : `${fmtBytes(entry.old_size)} → ${fmtBytes(entry.new_size)}`;
    return `<li><code>${symbol}</code> <span class="badge">${esc(entry.kind)}</span> <code>${esc(entry.relative)}</code> <span class="muted small">${size}</span></li>`;
  });
  const registry = diff.registry
    .filter((entry) => entry.kind !== "unchanged")
    .map((entry) => `<li><code>${entry.kind === "added" ? "+" : entry.kind === "removed" ? "-" : "~"}</code> registry ${esc(entry.key)}</li>`);
  $("#diff-result").innerHTML = `
    <div class="muted small">${t("added")}=${counts.added} ${t("removed")}=${counts.removed} ${t("modified")}=${counts.modified} ${t("unchanged")}=${counts.unchanged}</div>
    <ul>${rows.join("") || `<li class="muted">No file changes.</li>`}</ul>
    ${registry.length ? `<h3>Registry</h3><ul>${registry.join("")}</ul>` : ""}
  `;
  translateDom($("#diff-result"));
}

async function loadCustom() {
  state.custom = await api("list_custom_games", {}, "Loading custom games…");
  const list = $("#custom-list");
  if (!state.custom.length) {
    list.innerHTML = "No custom games.";
    translateDom(list);
    return;
  }
  list.innerHTML = state.custom
    .map(
      (game) => `<div class="custom-item">
        <div><div class="game-name">${esc(game.name)}</div><div class="muted small mono">${esc(game.key)}</div>
        <div class="muted small">${game.paths.map((p) => `<code>${esc(p)}</code>`).join(" ")}</div></div>
        <button class="btn small danger" data-action="remove-custom" data-game="${esc(game.name)}">Remove</button>
      </div>`
    )
    .join("");
  translateDom(list);
}

async function addCustomGame() {
  const name = $("#custom-name").value.trim();
  const paths = $("#custom-paths")
    .value.split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
  if (!name || !paths.length) {
    toast("Enter a game name and at least one save path.", "error");
    return;
  }
  const canonical = await api("add_custom_game", { name, paths, tag: "save" }, "Adding custom game…");
  toast(`Added ${paths.length} path(s) to ${canonical}.`, "ok");
  $("#custom-name").value = "";
  $("#custom-paths").value = "";
  await loadCustom();
  await scanGames().catch(() => {});
}

async function removeCustomGame(game) {
  if (!confirm(t("Remove custom entry {game}? Built-in manifest paths remain.", { game }))) return;
  await api("remove_custom_game", { game }, "Removing custom game…");
  toast(`Removed ${game}.`, "ok");
  await loadCustom();
  await scanGames().catch(() => {});
}

async function loadRoots() {
  const roots = await api("list_roots", {}, "Loading roots…");
  $("#roots-list").innerHTML = roots.length
    ? roots
        .map(
          (root) => `<div class="path-item">
            <div><span class="badge">${esc(root.kind)}</span> <code>${esc(root.path)}</code>
            ${root.store ? `<span class="muted small">store=${esc(root.store)}</span>` : ""}</div>
            <button class="btn small danger" data-action="remove-root" data-path="${esc(root.path)}">Remove</button>
          </div>`
        )
        .join("")
    : `<div class="muted">No roots configured.</div>`;
  translateDom($("#roots-list"));
}

async function addRoot() {
  const kind = $("#root-kind").value;
  const path = $("#root-path").value.trim();
  const store = $("#root-store").value.trim();
  if (!path) {
    toast("Enter a root path.", "error");
    return;
  }
  await api("add_root", { kind, path, store: store || null }, "Adding root…");
  $("#root-path").value = "";
  $("#root-store").value = "";
  toast("Root added.", "ok");
  await loadRoots();
}

async function removeRoot(path) {
  if (!confirm(t("Remove root {path}?", { path }))) return;
  await api("remove_root", { path }, "Removing root…");
  await loadRoots();
}

function credentials() {
  const server = $("#server-url").value.trim();
  const username = $("#username").value.trim();
  const password = $("#account-password").value;
  const passphrase = $("#passphrase").value || prompt(t("Sync passphrase:")) || "";
  const device_name = $("#device-name").value.trim();
  return { server, username, password, passphrase, device_name: device_name || null };
}

async function initAccount() {
  const creds = credentials();
  if (!creds.server || !creds.username || !creds.password || !creds.passphrase) {
    toast("Server, username, account password and sync passphrase are required.", "error");
    return;
  }
  localStorage.setItem("savesync.server", creds.server);
  localStorage.setItem("savesync.username", creds.username);
  await api("init_account", creds, "Creating account…");
  $("#account-password").value = "";
  $("#passphrase").value = "";
    toast(t("Account initialized and device unlocked."), "ok");
  await loadStatus();
}

async function loginAccount() {
  const creds = credentials();
  if (!creds.server || !creds.username || !creds.password || !creds.passphrase) {
    toast("Server, username, account password and sync passphrase are required.", "error");
    return;
  }
  localStorage.setItem("savesync.server", creds.server);
  localStorage.setItem("savesync.username", creds.username);
  await api("login", creds, "Signing in…");
  $("#account-password").value = "";
  $("#passphrase").value = "";
  toast(t("Signed in and unlocked."), "ok");
  await loadStatus();
}

async function unlock() {
  const passphrase = $("#passphrase").value || prompt(t("Sync passphrase:")) || "";
  if (!passphrase) return;
  await api("unlock", { passphrase }, "Unlocking…");
  $("#passphrase").value = "";
  toast("Unlocked.", "ok");
  await loadStatus();
}

async function lockApp() {
  await api("lock", {}, "Locking…");
  toast("Locked.", "ok");
  await loadStatus();
}

async function logout() {
  if (!confirm(t("Remove the local session token? You can log in again later."))) return;
  await api("logout", {}, "Logging out…");
  toast("Logged out.", "ok");
  await loadStatus();
}

async function openDirectoryPicker(target, mode = "folder") {
  if (!invoke) {
    toast("Folder browsing is only available in the desktop/mobile app.", "error");
    return;
  }
  dirPickerState.target = target;
  dirPickerState.mode = target === "root" ? "folder" : mode;
  dirPickerState.selectedFile = null;
  $("#dir-picker").classList.remove("hidden");
  updateDirectoryPickerChrome();
  const suggested = target === "root" ? $("#root-path").value.trim() : "";
  await loadDirectory(suggested || null, Boolean(suggested));
}

function updateDirectoryPickerChrome() {
  const fileMode = dirPickerState.mode === "file";
  const rootTarget = dirPickerState.target === "root";
  $("#dir-picker-title").textContent = t(fileMode ? "Choose save file" : "Choose folder");
  $("#dir-picker-sub").textContent = t(
    fileMode ? "Select one save file, or navigate to another folder." : "Select a save folder."
  );
  $("#dir-mode-switch").classList.toggle("hidden", rootTarget);
  $$('[data-action="dir-mode"]').forEach((button) => {
    button.classList.toggle("active", button.dataset.mode === dirPickerState.mode);
  });
  const choose = $("#dir-choose-button");
  choose.textContent = t(fileMode ? "Use this file" : "Use this folder");
  choose.disabled = fileMode && !dirPickerState.selectedFile;
  const systemButton = $('[data-action="dir-system"]');
  if (systemButton) {
    systemButton.classList.toggle(
      "hidden",
      /Android/i.test(navigator.userAgent) && !fileMode
    );
  }
  const selected = $("#dir-selected");
  selected.textContent = dirPickerState.selectedFile
    ? `${t("Selected file")}: ${dirPickerState.selectedFile.path}`
    : "";
}

async function loadDirectory(path, fallbackToHome = false) {
  const token = ++dirPickerState.token;
  const list = $("#dir-list");
  list.replaceChildren();
  const loading = document.createElement("div");
  loading.className = "muted small";
  loading.textContent = t("Loading…");
  list.append(loading);
  try {
    const data = await invoke("list_directories", { path: path || null });
    if (token !== dirPickerState.token) return;
    dirPickerState.current = data.current;
    dirPickerState.parent = data.parent;
    dirPickerState.directories = data.directories || [];
    dirPickerState.files = data.files || [];
    dirPickerState.selectedFile = null;
    $("#dir-current").textContent = data.current;
    const pathInput = $("#dir-path-input");
    if (pathInput) pathInput.value = data.current;
    const up = $('[data-action="dir-up"]');
    if (up) up.disabled = !data.parent;
    renderDirectoryList();
    updateDirectoryPickerChrome();
  } catch (error) {
    if (fallbackToHome) {
      return loadDirectory(null, false);
    }
    if (token !== dirPickerState.token) return;
    list.replaceChildren();
    const failed = document.createElement("div");
    failed.className = "muted small";
    failed.textContent = String(error);
    list.append(failed);
    toast(String(error), "error");
  }
}

function renderDirectoryList() {
  const list = $("#dir-list");
  list.replaceChildren();
  const entries = [...dirPickerState.directories];
  if (dirPickerState.mode === "file") entries.push(...dirPickerState.files);
  if (!entries.length) {
    const empty = document.createElement("div");
    empty.className = "muted small";
    empty.textContent = t("This folder is empty.");
    list.append(empty);
    return;
  }
  for (const directory of dirPickerState.directories) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "btn dir-item";
    button.textContent = directory.name;
    button.title = directory.path;
    button.addEventListener("click", () => loadDirectory(directory.path));
    list.append(button);
  }
  if (dirPickerState.mode !== "file") return;
  if (!dirPickerState.files.length) {
    const empty = document.createElement("div");
    empty.className = "muted small";
    empty.textContent = t("No files in this folder.");
    list.append(empty);
    return;
  }
  for (const file of dirPickerState.files) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = `btn dir-item file-item${
      dirPickerState.selectedFile?.path === file.path ? " selected" : ""
    }`;
    const name = document.createElement("span");
    name.textContent = file.name;
    const meta = document.createElement("span");
    meta.className = "dir-meta";
    meta.textContent = fmtBytes(file.size);
    button.append(name, meta);
    button.title = file.path;
    button.addEventListener("click", () => {
      dirPickerState.selectedFile = file;
      renderDirectoryList();
      updateDirectoryPickerChrome();
    });
    button.addEventListener("dblclick", () => {
      dirPickerState.selectedFile = file;
      chooseDirectory();
    });
    list.append(button);
  }
}

function setDirectoryMode(mode) {
  if (dirPickerState.target === "root" && mode !== "folder") return;
  dirPickerState.mode = mode;
  dirPickerState.selectedFile = null;
  renderDirectoryList();
  updateDirectoryPickerChrome();
}

function applyPickedPath(path) {
  if (!path) return;
  if (dirPickerState.target === "custom") {
    const field = $("#custom-paths");
    const paths = parseLines(field.value);
    if (!paths.includes(path)) paths.push(path);
    field.value = paths.join("\n");
  } else if (dirPickerState.target === "root") {
    $("#root-path").value = path;
  }
  toast(t("Selected {path}.", { path }), "ok");
  closeDirectoryPicker();
}

function chooseDirectory() {
  if (dirPickerState.mode === "file") {
    if (!dirPickerState.selectedFile) {
      toast("Select a file first.", "error");
      return;
    }
    applyPickedPath(dirPickerState.selectedFile.path);
    return;
  }
  applyPickedPath(dirPickerState.current);
}

async function chooseSystemPath() {
  try {
    const path = await invoke("pick_system_path", {
      directory: dirPickerState.mode === "folder",
    });
    if (!path) return;
    applyPickedPath(path);
  } catch (error) {
    toast(String(error), "error");
  }
}

function closeDirectoryPicker() {
  dirPickerState.token += 1;
  dirPickerState.target = null;
  dirPickerState.selectedFile = null;
  $("#dir-picker").classList.add("hidden");
}

async function updateManifest() {
  const url = $("#manifest-url").value.trim();
  if (url) localStorage.setItem("savesync.manifestUrl", url);
  const buttons = $$('[data-action="manifest-update"]');
  buttons.forEach((button) => {
    button.disabled = true;
  });
  const progress = $("#manifest-progress");
  const bar = $("#manifest-progress-bar");
  const text = $("#manifest-progress-text");
  progress.classList.remove("hidden");
  bar.style.width = "0%";
  text.textContent = t("Connecting to manifest server…");
  try {
    const result = await invoke("manifest_update", { url: url || null });
    toast(
      result.updated
        ? t("Manifest updated: {games} games ({bytes}).", {
            games: result.games,
            bytes: fmtBytes(result.bytes),
          })
        : t("Manifest is already up to date."),
      "ok"
    );
    text.textContent = t("Manifest download complete.");
    bar.style.width = "100%";
    await loadStatus();
  } catch (error) {
    toast(String(error), "error");
    text.textContent = t("Manifest download failed.");
  } finally {
    buttons.forEach((button) => {
      button.disabled = false;
    });
    setTimeout(() => progress.classList.add("hidden"), 1500);
  }
}

async function testConnection() {
  const url = $("#server-url").value.trim();
  if (!url) {
    toast("Enter a server URL first.", "error");
    return;
  }
  const info = await api("test_server", { url }, "Testing connection…");
  $("#server-test").textContent = `${info.name} · SaveSync ${info.version} · ${info.latency_ms} ms${
    info.registration_enabled ? ` · ${t("registration open")}` : ""
  }`;
  toast(
    t("Connected to {name} in {latency} ms.", {
      name: info.name,
      latency: info.latency_ms,
    }),
    "ok"
  );
}

async function discoverServers() {
  showView("settings");
  const list = $("#discovered-list");
  const buttons = $$('[data-action="discover"]');
  buttons.forEach((button) => {
    button.disabled = true;
  });
  list.innerHTML = `<div class="muted">${esc(
    t("Scanning UDP 8788 and probing local subnets on TCP 8787…")
  )}</div>`;
  let result;
  try {
    result = await invoke("scan_lan", { timeout_ms: 3500 });
  } catch (error) {
    list.innerHTML = `<div class="muted">${esc(
      t("Scan failed: {error}", { error: String(error) })
    )}</div>`;
    return;
  } finally {
    buttons.forEach((button) => {
      button.disabled = false;
    });
  }
  const servers = result?.servers || [];
  const local = (result?.local_addresses || []).join(", ") || "unknown";
  if (!servers.length) {
    list.innerHTML = `<div class="muted">${esc(
      t(
        "No SaveSync server found. This device's IPv4: {ip}. Check: phone and PC on the same Wi-Fi; server started with --bind 0.0.0.0:8787; Windows Firewall allows TCP 8787 and UDP 8788.",
        { ip: local }
      )
    )}</div>`;
    return;
  }
  list.innerHTML = servers
    .map(
      (server) => `<div class="path-item">
        <div><strong>${esc(server.name)}</strong> <code>${esc(server.url)}</code>
        <div class="muted small">${esc(server.address)} · v${esc(server.version)}</div></div>
        <button class="btn small primary" data-action="use-server" data-url="${esc(server.url)}">${esc(
          t("Connect")
        )}</button>
      </div>`
    )
    .join("");
}

async function useServer(url) {
  $("#server-url").value = url;
  localStorage.setItem("savesync.server", url);
  toast("Server selected; testing connection…", "ok");
  await testConnection().catch(() => {});
}

function openSettings() {
  showView("settings");
  const connection = $("#view-settings details");
  if (connection) connection.open = true;
  $("#server-url")?.focus();
}

function togglePassphrase(button) {
  const input = $("#passphrase");
  const visible = input.type === "text";
  input.type = visible ? "password" : "text";
  button.textContent = t(visible ? "Show" : "Hide");
}

function handleAction(action, button) {
  const game = button.dataset.game;
  const snapshot = button.dataset.snapshot;
  switch (action) {
    case "scan":
      return scanGames();
    case "sync-all":
      return syncAll();
    case "backup":
      return backupGame(game);
    case "sync-game":
      return syncGame(game);
    case "history":
      state.selectedGame = game;
      showView("history");
      $("#history-game").value = game;
      return loadHistory();
    case "details":
      return loadGameDetails(game);
    case "preview":
      return previewRestore(game, snapshot);
    case "set-head":
      return setHead(game, snapshot);
    case "adopt-branch":
      return adoptBranch(game, snapshot);
    case "pin-snapshot":
      return pinSnapshot(game, snapshot, button.dataset.pinned === "true");
    case "save-policy":
      return savePolicy();
    case "save-auto-sync":
      return saveAutoSyncSettings();
    case "diff":
      return runDiff();
    case "confirm-restore":
      return confirmRestore();
    case "load-history":
      return loadHistory();
    case "add-custom":
      return addCustomGame();
    case "browse-custom":
      return openDirectoryPicker("custom", "folder");
    case "browse-custom-file":
      return openDirectoryPicker("custom", "file");
    case "browse-root":
      return openDirectoryPicker("root", "folder");
    case "dir-up":
      return dirPickerState.parent ? loadDirectory(dirPickerState.parent) : undefined;
    case "dir-go":
      return loadDirectory($("#dir-path-input").value.trim() || null);
    case "dir-mode":
      return setDirectoryMode(button.dataset.mode);
    case "dir-system":
      return chooseSystemPath();
    case "dir-choose":
      return chooseDirectory();
    case "close-dir-picker":
      return closeDirectoryPicker();
    case "remove-custom":
      return removeCustomGame(game);
    case "add-root":
      return addRoot();
    case "remove-root":
      return removeRoot(button.dataset.path);
    case "init-account":
      return initAccount();
    case "login":
      return loginAccount();
    case "unlock":
      return unlock();
    case "lock":
      return lockApp();
    case "logout":
      return logout();
    case "manifest-update":
      return updateManifest();
    case "test-connection":
      return testConnection();
    case "discover":
      return discoverServers();
    case "use-server":
      return useServer(button.dataset.url);
    case "open-settings":
      return openSettings();
    case "toggle-passphrase":
      return togglePassphrase(button);
    default:
      return undefined;
  }
}

function wire() {
  $$(".nav-item").forEach((button) =>
    button.addEventListener("click", () => showView(button.dataset.view))
  );
  document.addEventListener("click", (event) => {
    const button = event.target.closest("[data-action]");
    if (!button) return;
    event.preventDefault();
    const menu = button.closest(".tools-menu");
    if (menu) menu.removeAttribute("open");
    Promise.resolve(handleAction(button.dataset.action, button)).catch(() => {});
  });
  $("#game-search").addEventListener("input", renderGames);
  $("#history-game").addEventListener("change", () => {
    state.selectedGame = $("#history-game").value;
  });
  $("#dir-path-input").addEventListener("keydown", (event) => {
    if (event.key === "Enter") {
      event.preventDefault();
      Promise.resolve(handleAction("dir-go", event.target)).catch(() => {});
    }
  });
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && !$("#dir-picker").classList.contains("hidden")) {
      closeDirectoryPicker();
    }
  });
  if (i18n) {
    for (const selector of ["#language-select", "#language-select-settings"]) {
      const select = $(selector);
      if (!select) continue;
      select.value = i18n.getLang();
      select.addEventListener("change", () => {
        i18n.setLang(select.value);
        location.reload();
      });
    }
  }
}

async function wireTauriEvents() {
  const event = window.__TAURI__?.event;
  if (!event?.listen) return;
  await event.listen("tray-sync", () => {
    if (state.status?.unlocked) {
      syncAll().catch(() => {});
    } else {
      showView("settings");
      toast("Unlock SaveSync before syncing.", "error");
    }
  });
  await event.listen("manifest-progress", (payload) => {
    const data = payload?.payload || {};
    const progress = $("#manifest-progress");
    if (!progress) return;
    progress.classList.remove("hidden");
    const bar = $("#manifest-progress-bar");
    const text = $("#manifest-progress-text");
    const total = Number(data.total || 0);
    const downloaded = Number(data.downloaded || 0);
    if (data.phase === "trying") {
      bar.style.width = "0%";
      text.textContent = t("Connecting to manifest server…");
    } else if (data.phase === "progress") {
      const percent = total ? Math.min(100, Math.round((downloaded / total) * 100)) : 0;
      bar.style.width = `${percent}%`;
      text.textContent = `${t("Downloading manifest…")} ${percent}% (${fmtBytes(downloaded)}${
        total ? ` / ${fmtBytes(total)}` : ""
      })`;
    } else if (data.phase === "done") {
      bar.style.width = "100%";
      text.textContent = t("Manifest download complete.");
    } else if (data.phase === "error") {
      text.textContent = t("Manifest source failed; trying fallback…");
    }
  });
  await event.listen("auto-sync-result", (payload) => {
    const data = payload?.payload || {};
    toast(
      `Auto-sync ${data.ok ? "finished" : "failed"} for ${data.game || "game"}${data.message ? `: ${data.message}` : ""}.`,
      data.ok ? "ok" : "error"
    );
    if (data.ok) scanGames().catch(() => {});
  });
}

async function init() {
  translateDom(document.body);
  if (!invoke) {
    $("#toast").textContent = "Tauri bridge unavailable. Run this UI through `npm run dev` or the packaged app.";
    $("#toast").className = "toast error";
    $("#toast").classList.remove("hidden");
    return;
  }
  try {
    await loadStatus();
    await wireTauriEvents();
    await loadCustom().catch(() => {});
    await loadRoots().catch(() => {});
    if (state.status?.unlocked && state.status?.manifest_present) {
      await scanGames().catch(() => {});
    }
  } catch (error) {
    console.error(error);
  }
}

wire();
init();
