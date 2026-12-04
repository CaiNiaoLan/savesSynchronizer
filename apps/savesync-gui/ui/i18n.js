(function () {
  const zh = {
    "encrypted save sync": "端到端加密存档同步",
    "Dashboard": "总览",
    "Games": "游戏",
    "History": "历史",
    "Settings": "设置",
    "Scan, back up and restore game saves.": "扫描、备份和还原游戏存档。",
    "Inspect save paths and add custom games.": "查看存档路径并添加自定义游戏。",
    "Preview, diff and restore historical snapshots.": "预览、对比并还原历史版本。",
    "Connection, manifest and roots.": "连接、清单和根目录。",
    "Update manifest": "更新清单",
    "Sync all": "全部同步",
    "Server": "服务器",
    "Account": "账号",
    "Device": "设备",
    "Manifest": "清单",
    "not configured": "未配置",
    "not signed in": "未登录",
    "downloaded": "已下载",
    "missing": "缺失",
    "unlocked": "已解锁",
    "locked": "已锁定",
    "loading…": "加载中…",
    "Installed games": "已安装游戏",
    "Local saves detected from the manifest and your roots.": "从清单和根目录检测到的本地存档。",
    "Filter games…": "过滤游戏…",
    "Scan": "扫描",
    "Game": "游戏",
    "Files": "文件",
    "Size": "大小",
    "Store": "商店",
    "Actions": "操作",
    "No games detected. Press Scan.": "未检测到游戏，请点击扫描。",
    "Select a game to inspect its paths.": "选择游戏查看路径。",
    "No games loaded.": "尚未加载游戏。",
    "Game details": "游戏详情",
    "Paths, resolved files and policy.": "路径、解析出的文件和策略。",
    "Select a game.": "请选择游戏。",
    "Custom games & paths": "自定义游戏与路径",
    "Add games that are not in the built-in manifest.": "添加内置清单之外的游戏。",
    "Game name": "游戏名称",
    "Save paths (one per line, absolute or": "存档路径（每行一个，绝对路径或",
    "Add custom game": "添加自定义游戏",
    "No custom games.": "没有自定义游戏。",
    "Snapshot history": "版本历史",
    "Preview and restore any historical version.": "预览并还原任意历史版本。",
    "Load": "加载",
    "Snapshot": "版本",
    "When": "时间",
    "No snapshots.": "没有历史版本。",
    "Select a game and press Load.": "选择游戏并点击加载。",
    "Conflict branches": "冲突分支",
    "Snapshots created by": "由",
    "Adopting one moves the remote head.": "采纳某个分支会移动远端 head。",
    "No conflict branches.": "没有冲突分支。",
    "Diff": "差异",
    "Compare two snapshots.": "对比两个版本。",
    "from snapshot id": "起始版本 ID",
    "to snapshot id (default: head)": "目标版本 ID（默认 head）",
    "Compare": "对比",
    "No diff yet.": "尚无差异结果。",
    "Restore preview": "还原预览",
    "Nothing is written until you confirm.": "确认前不会写入任何文件。",
    "Preview a snapshot from the history table.": "从历史表中选择版本预览。",
    "Restore this version": "还原此版本",
    "Session": "会话",
    "Language, lock and sign out.": "语言、锁定和退出登录。",
    "Language": "语言",
    "On Android, grant All files access in system settings to read emulator/game folders. This test APK shows a permission guide on first launch.":
      "Android 上需要在系统设置中授予“所有文件访问”权限，才能读取模拟器/游戏存档目录。此测试 APK 首次启动会显示授权引导。",
    "Connection": "连接",
    "Create the first device or sign in on a new one.": "创建首个设备或登录新设备。",
    "Server URL": "服务器地址",
    "Username": "用户名",
    "Account password": "账号密码",
    "Sync passphrase": "同步口令",
    "Device name": "设备名称",
    "Init account": "初始化账号",
    "Login": "登录",
    "Unlock": "解锁",
    "Test connection": "测试连接",
    "Discover LAN": "发现局域网",
    "Scan LAN": "扫描局域网",
    "Connect": "连接",
    "Automatic sync": "自动同步",
    "Enable background auto-sync": "启用后台自动同步",
    "Sync after game exit": "游戏退出后同步",
    "Upload while playing when saves change": "游戏中存档变化时上传",
    "Process poll (seconds)": "进程检测间隔（秒）",
    "Save compare (seconds)": "存档对比间隔（秒）",
    "Stable checks": "稳定检测次数",
    "Save auto-sync settings": "保存自动同步设置",
    "Only games with process names in their policy are monitored. Turn off background auto-sync to upload manually.":
      "只有策略中配置了进程名的游戏才会被监控。关闭后台自动同步后可完全手动上传。",
    "LAN discovery uses UDP broadcast. Plain HTTP on a LAN exposes session tokens to that network; save contents remain end-to-end encrypted. Use HTTPS or a trusted LAN.":
      "局域网发现使用 UDP 广播。局域网内的明文 HTTP 会暴露会话令牌；存档内容仍为端到端加密。建议使用 HTTPS 或可信局域网。",
    "Ludusavi primary manifest and emulator add-ons.": "Ludusavi 主清单与模拟器补充清单。",
    "Manifest URL": "清单地址",
    "Download / update": "下载 / 更新",
    "Roots": "根目录",
    "Extra game libraries or save folders.": "额外的游戏库或存档目录。",
    "store (optional)": "商店（可选）",
    "Add root": "添加根目录",
    "No roots configured.": "尚未配置根目录。",
    "Paths": "路径",
    "Where SaveSync keeps its data.": "SaveSync 的数据存放位置。",
    "Lock": "锁定",
    "Logout": "退出登录",
    "Backup": "备份",
    "Sync": "同步",
    "Details": "详情",
    "Preview": "预览",
    "Set head": "设为 head",
    "Pin": "固定",
    "Unpin": "取消固定",
    "Adopt as head": "采纳为 head",
    "Use": "使用",
    "Edit policy": "编辑策略",
    "Process names — one per line": "进程名 — 每行一个",
    "Portability": "可移植性",
    "Excluded manifest templates — one per line": "排除的清单模板 — 每行一个",
    "Auto-sync": "自动同步",
    "Upload while playing": "游戏中上传",
    "Save compare (seconds)": "存档对比（秒）",
    "include config files": "包含配置文件",
    "include save states": "包含即时存档",
    "disable sync for this game": "禁用此游戏同步",
    "Save policy": "保存策略",
    "Current policy": "当前策略",
    "Manifest paths": "清单路径",
    "Resolved files": "解析出的文件",
    "warnings": "警告",
    "Pinned": "已固定",
    "pinned": "已固定",
    "head": "head",
    "branch": "分支",
    "create": "新建",
    "overwrite": "覆盖",
    "unchanged": "未变化",
    "added": "新增",
    "removed": "删除",
    "modified": "修改",
    "Working…": "处理中…",
    "Loading status…": "加载状态…",
    "Scanning saves…": "扫描存档…",
    "Syncing all games…": "同步全部游戏…",
    "Inspecting game…": "读取游戏信息…",
    "Loading history for": "加载历史",
    "Building restore preview…": "生成还原预览…",
    "Restoring": "正在还原",
    "Updating remote head…": "更新远端 head…",
    "Comparing snapshots…": "对比版本…",
    "Saving policy…": "保存策略…",
    "Saving auto-sync settings…": "保存自动同步设置…",
    "Loading custom games…": "加载自定义游戏…",
    "Adding custom game…": "添加自定义游戏…",
    "Removing custom game…": "移除自定义游戏…",
    "Loading roots…": "加载根目录…",
    "Adding root…": "添加根目录…",
    "Removing root…": "移除根目录…",
    "Creating account…": "创建账号…",
    "Signing in…": "登录中…",
    "Unlocking…": "解锁中…",
    "Locking…": "锁定中…",
    "Logging out…": "退出中…",
    "Downloading manifest…": "下载清单…",
    "Searching the LAN…": "搜索局域网…",
    "Testing connection…": "测试连接…",
    "Pinning snapshot…": "固定版本…",
    "Unpinning snapshot…": "取消固定…",
    "Adopting branch…": "采纳分支…",
    "No SaveSync server answered. Check UDP discovery port 8788 and the LAN firewall.":
      "没有服务器响应。请检查 UDP 8788 端口和局域网防火墙。",
    "Enter a server URL first.": "请先填写服务器地址。",
    "Enter a game name and at least one save path.": "请填写游戏名称和至少一个存档路径。",
    "Select a game first.": "请先选择游戏。",
    "Choose a game and enter the 'from' snapshot id.": "请选择游戏并填写起始版本 ID。",
    "Unlock SaveSync before syncing.": "请先解锁 SaveSync。",
    "SaveSync is locked. Enter the sync passphrase and press Unlock.":
      "SaveSync 已锁定。请输入同步口令并点击解锁。",
    "Configure this device first (Init account or Login).": "请先配置设备（初始化账号或登录）。",
    "Manifest not downloaded yet. Open Settings and update it.": "尚未下载清单，请到设置中更新。",
    "Server URL selected.": "已选择服务器地址。",
    "Per-game policy saved.": "游戏策略已保存。",
    "Auto-sync settings saved.": "自动同步设置已保存。",
    "Snapshot pinned (retention/prune keeps it).": "版本已固定（保留策略会保留它）。",
    "Snapshot unpinned.": "已取消固定。",
    "Locked.": "已锁定。",
    "Unlocked.": "已解锁。",
    "Logged out.": "已退出登录。",
    "Root added.": "根目录已添加。",
    "Manifest is already up to date.": "清单已是最新。",
    "No SaveSync servers found on the LAN.": "局域网内没有发现 SaveSync 服务器。",
    "Remove": "移除",
    "No file changes.": "没有文件变化。",
    "Registry": "注册表",
    "No primary manifest downloaded yet.": "尚未下载主清单。",
    "Manifest directory:": "清单目录：",
    "Detected {count} installed game(s).": "检测到 {count} 个已安装游戏。",
    "Tauri bridge unavailable. Run this UI through `npm run dev` or the packaged app.":
      "Tauri 桥接不可用。请通过 `npm run dev` 或打包后的应用打开此界面。",
    "No games detected. Press Scan.": "未检测到游戏，请点击扫描。",
    "No games loaded.": "尚未加载游戏。",
    "No snapshots.": "没有历史版本。",
    "No custom games.": "没有自定义游戏。",
    "No roots configured.": "尚未配置根目录。",
    "No conflict branches.": "没有冲突分支。",
    "No file changes.": "没有文件变化。",
    "Nothing to sync.": "没有需要同步的内容。",
    "installed": "已安装",
    "not found": "未找到",
    "Disabled": "已禁用",
    "yes": "是",
    "no": "否",
    "Processes": "进程",
    "Excluded": "已排除",
    "inherit": "继承",
    "enabled": "启用",
    "disabled": "禁用",
    "Connecting to manifest server…": "正在连接清单服务器…",
    "Downloading manifest…": "正在下载清单…",
    "Manifest download complete.": "清单下载完成。",
    "Manifest download failed.": "清单下载失败。",
    "Manifest source failed; trying fallback…": "清单源失败，正在尝试镜像…",
    "Choose folder": "选择文件夹",
    "Choose folder…": "选择文件夹…",
    "Up": "上一级",
    "Use this folder": "使用此文件夹",
    "Close": "关闭",
    "Loading…": "加载中…",
    "No subfolders.": "没有子文件夹。",
    "Go": "前往",
  };

  const dictionaries = { en: {}, "zh-CN": zh };
  let lang =
    localStorage.getItem("savesync.lang") ||
    (navigator.language && navigator.language.toLowerCase().startsWith("zh") ? "zh-CN" : "en");
  if (!dictionaries[lang]) lang = "en";

  function t(text, params) {
    let out = dictionaries[lang] && dictionaries[lang][text] ? dictionaries[lang][text] : text;
    if (params) {
      for (const [key, value] of Object.entries(params)) {
        out = out.replaceAll(`{${key}}`, String(value));
      }
    }
    return out;
  }

  const skipTags = new Set(["SCRIPT", "STYLE", "CODE", "PRE", "TEXTAREA"]);

  function translateDom(root = document.body) {
    if (lang === "en" || !root) return;
    const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    const nodes = [];
    while (walker.nextNode()) nodes.push(walker.currentNode);
    for (const node of nodes) {
      const parent = node.parentElement;
      if (!parent || skipTags.has(parent.tagName)) continue;
      const raw = node.nodeValue;
      const trimmed = raw.trim();
      if (!trimmed) continue;
      const translated = t(trimmed);
      if (translated !== trimmed) node.nodeValue = raw.replace(trimmed, translated);
    }
    root.querySelectorAll("[placeholder]").forEach((element) => {
      const value = element.getAttribute("placeholder");
      if (value) element.setAttribute("placeholder", t(value));
    });
    root.querySelectorAll("[title]").forEach((element) => {
      const value = element.getAttribute("title");
      if (value) element.setAttribute("title", t(value));
    });
  }

  function setLang(next) {
    lang = dictionaries[next] ? next : "en";
    localStorage.setItem("savesync.lang", lang);
  }

  function getLang() {
    return lang;
  }

  document.documentElement.lang = lang;
  window.SaveSyncI18n = { t, translateDom, setLang, getLang };
})();
