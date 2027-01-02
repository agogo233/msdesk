// @author kongweiguang
// 远程会话文件抽屉与远端应用目录 V2 渲染器：
// - 右侧 400px 64 KiB 流式上传/下载任务列表（严格用 textContent 防文件名 XSS）；
// - 远端目录浏览与一键流式下载；
// - WASM 纯 Rust 拼音搜索远端应用列表（含空搜索安静提示与仅观看门禁）。

import { formatBytes, formatSpeed } from "./files.js";

const $ = (id) => document.getElementById(id);

/**
 * 使用 WASM 纯 Rust 拼音引擎过滤并渲染远端应用目录 V2（含空搜索安静提示与仅观看门禁）。
 */
export function renderAppsV2List(state, closePopovers, showToast) {
  const box = $("apps-v2-list");
  if (!box) return;
  const query = $("apps-v2-search")?.value || "";
  const wasm = state.transport?.wasm;
  box.replaceChildren();
  if (!state.grantedFullControl || state.viewOnly) {
    const tip = document.createElement("div");
    tip.className = "hint";
    tip.textContent = "仅观看模式下不可远程启动应用";
    box.appendChild(tip);
    return;
  }
  const matched = state.appsV2.filter((app) =>
    wasm ? wasm.wasm_matches_app_query(query, app.name, app.english_name || null, app.window_titles || []) : true
  );
  if (!matched.length) {
    const empty = document.createElement("div");
    empty.className = "hint";
    empty.style.cssText = "display:flex;align-items:center;justify-content:space-between;gap:8px;padding:4px 2px;";
    const txt = document.createElement("span");
    txt.textContent = query.trim() ? "未找到匹配的应用" : "暂无可启动应用或正在同步列表";
    empty.appendChild(txt);
    if (query.trim()) {
      const clearBtn = document.createElement("button");
      clearBtn.type = "button";
      clearBtn.className = "btn btn-sm btn-ghost";
      clearBtn.textContent = "清空";
      clearBtn.onclick = () => {
        $("apps-v2-search").value = "";
        renderAppsV2List(state, closePopovers, showToast);
        $("apps-v2-search").focus();
      };
      empty.appendChild(clearBtn);
    }
    box.appendChild(empty);
    return;
  }
  for (const app of matched.slice(0, 30)) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "menu-row";
    const nameSpan = document.createElement("span");
    nameSpan.textContent = app.name;
    const tagSpan = document.createElement("span");
    tagSpan.className = "mono cc-meta";
    tagSpan.textContent = app.is_running ? "运行中" : "启动";
    btn.append(nameSpan, tagSpan);
    btn.onclick = () => {
      if (!state.grantedFullControl || state.viewOnly) {
        showToast("当前为仅观看模式，禁止启动远端应用");
        return;
      }
      state.transport?.sendControlMsg({
        LaunchRemoteApp: { name: app.name, executable_path: app.executable_path, args: [] },
      });
      closePopovers();
      showToast(`已请求启动 ${app.name}`);
    };
    box.appendChild(btn);
  }
}

/**
 * 渲染右侧 400px 抽屉的 64 KiB 流式上传/下载任务列表（安全使用 DOM API 防文件名 XSS）。
 */
export function renderTransferList(state, tasks) {
  const box = $("transfer-list");
  if (!box) return;
  box.replaceChildren();
  if (!tasks.length) {
    const empty = document.createElement("p");
    empty.className = "hint";
    empty.textContent = "将本地大文件直接拖入远程画布，或点击右上角「上传文件」。";
    box.appendChild(empty);
    return;
  }
  for (const t of tasks) {
    const pct = t.totalBytes > 0 ? Math.min(100, Math.round((t.transferredBytes / t.totalBytes) * 100)) : 0;
    const item = document.createElement("div");
    item.className = "transfer-item";

    const head = document.createElement("div");
    head.style.cssText = "display:flex;justify-content:space-between;gap:6px;";
    const strong = document.createElement("strong");
    strong.textContent = `${t.direction === "upload" ? "↑" : "↓"} ${t.fileName}`;
    const pctEl = document.createElement("span");
    pctEl.className = "mono";
    pctEl.textContent = `${pct}%`;
    head.append(strong, pctEl);

    const track = document.createElement("div");
    track.className = "progress-track";
    const fill = document.createElement("div");
    fill.className = "progress-fill";
    fill.style.width = `${pct}%`;
    track.appendChild(fill);

    const meta = document.createElement("div");
    meta.style.cssText = "display:flex;justify-content:space-between;color:var(--muted);";
    const detailSpan = document.createElement("span");
    detailSpan.textContent = t.detail;
    const speedSpan = document.createElement("span");
    speedSpan.className = "mono";
    speedSpan.textContent = `${formatBytes(t.transferredBytes)} / ${formatBytes(t.totalBytes)} · ${formatSpeed(t.speedBps)}`;
    meta.append(detailSpan, speedSpan);

    item.append(head, track, meta);
    if (t.state === "in_progress" || t.state === "handshaking") {
      const cancelBtn = document.createElement("button");
      cancelBtn.type = "button";
      cancelBtn.className = "btn btn-sm btn-ghost";
      cancelBtn.textContent = "取消";
      cancelBtn.onclick = () => state.files?.cancelTask(t.id);
      item.appendChild(cancelBtn);
    }
    box.appendChild(item);
  }
}

/**
 * 加载并渲染远端文件浏览器目录（安全使用 `textContent` 防特殊文件名注入）。
 */
export async function loadRemoteDir(state, showToast, path = "") {
  if (!state.files) return;
  try {
    const listing = await state.files.browseRemote(path);
    state.fsPath = listing.path || "";
    state.fsParent = listing.parent || null;
    $("fs-current-path").textContent = state.fsPath || "此电脑";
    const box = $("fs-entry-list");
    box.replaceChildren();
    for (const entry of listing.entries || []) {
      const row = document.createElement("div");
      row.className = "fs-row";
      const isDir = entry.kind !== "File";
      const left = document.createElement("span");
      left.textContent = `${isDir ? "📁" : "📄"} ${entry.name}`;
      const right = document.createElement("span");
      right.className = "mono";
      right.style.color = "var(--muted)";
      right.textContent = isDir ? "打开" : formatBytes(entry.size_bytes);
      row.append(left, right);
      row.onclick = () => {
        if (isDir) loadRemoteDir(state, showToast, entry.path);
        else state.files.downloadFile(entry.path, entry.name).catch((e) => showToast(`下载失败：${e.message}`));
      };
      box.appendChild(row);
    }
  } catch (err) {
    const box = $("fs-entry-list");
    box.replaceChildren();
    const p = document.createElement("p");
    p.className = "hint";
    p.textContent = `目录加载失败：${err.message}`;
    box.appendChild(p);
  }
}
