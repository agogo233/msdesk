/* @author kongweiguang */
/* nnDesk Server 管理后台：单页应用，零依赖纯 Fetch API；与 /web/ 主控端完全隔离。
   交互约定：所有表格操作走事件委托；全部用户可控文本经 esc() 转义；登录先赋值令牌再验证。 */

const API_BASE = '/api/v1/admin';
const TOKEN_STORAGE_KEY = 'nnDesk.adminToken';

const els = {
  status: document.getElementById('admin-status'),
  logoutBtn: document.getElementById('btn-admin-logout'),
  nav: document.getElementById('admin-nav'),
  loginForm: document.getElementById('login-form'),
  tokenInput: document.getElementById('admin-token'),
  loginError: document.getElementById('login-error'),
  statsGrid: document.getElementById('stats-grid'),
  configTable: document.getElementById('config-table'),
  usersTable: document.getElementById('users-table'),
  usersSubtitle: document.getElementById('users-subtitle'),
  userSearch: document.getElementById('user-search'),
  sessionsTable: document.getElementById('sessions-table'),
  inviteDisplay: document.getElementById('invite-code-display'),
  copyInviteBtn: document.getElementById('btn-copy-invite'),
  rotateInviteBtn: document.getElementById('btn-rotate-invite'),
  inviteHint: document.getElementById('invite-hint'),
  modal: document.getElementById('user-modal'),
  modalBody: document.getElementById('user-modal-body'),
  toast: document.getElementById('toast'),
};

let adminToken = '';
let lastUsers = [];
let toastTimer = 0;

/* ===== 通用工具 ===== */

function esc(value) {
  return String(value)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function toast(message, isError = false) {
  els.toast.textContent = message;
  els.toast.className = 'toast' + (isError ? ' error' : '');
  els.toast.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    els.toast.hidden = true;
  }, 3000);
}

async function apiFetch(path, options = {}) {
  const response = await fetch(API_BASE + path, {
    ...options,
    headers: {
      ...(options.headers || {}),
      'X-Admin-Token': adminToken,
      ...(options.body ? { 'Content-Type': 'application/json' } : {}),
    },
  });
  if (response.status === 401) {
    onAuthLost();
    return null;
  }
  if (!response.ok) {
    let message = `HTTP ${response.status}`;
    try {
      const body = await response.json();
      if (body && body.error && body.error.message) {
        message = body.error.message;
      }
    } catch {
      /* 非 JSON 响应保持默认文案 */
    }
    const error = new Error(message);
    error.status = response.status;
    throw error;
  }
  return response.json();
}

function formatTime(iso) {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) {
    return iso;
  }
  const pad = (value) => String(value).padStart(2, '0');
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

function setStatus(authenticated) {
  els.status.textContent = authenticated ? '已认证' : '未认证';
  els.status.className = 'status-badge' + (authenticated ? ' online' : '');
  els.nav.hidden = !authenticated;
  els.logoutBtn.hidden = !authenticated;
}

function onAuthLost() {
  adminToken = '';
  sessionStorage.removeItem(TOKEN_STORAGE_KEY);
  setStatus(false);
  showView('login');
  showLoginError('管理令牌无效或已失效，请重新登录');
}

function showLoginError(message) {
  els.loginError.textContent = message;
  els.loginError.hidden = !message;
}

function showView(name) {
  document.querySelectorAll('.view').forEach((section) => {
    const active = section.id === `view-${name}`;
    section.classList.toggle('active', active);
    section.hidden = !active;
  });
  document.querySelectorAll('.nav-item').forEach((item) => {
    item.classList.toggle('active', item.dataset.view === name);
  });
}

/* ===== 顶栏导航（动态构建）===== */

const NAV_ITEMS = [
  { view: 'dashboard', label: '仪表盘' },
  { view: 'users', label: '用户管理' },
  { view: 'sessions', label: '活跃会话' },
  { view: 'invite', label: '邀请码' },
];

els.nav.innerHTML = NAV_ITEMS.map(
  (item) => `<button type="button" class="nav-item" data-view="${item.view}">${esc(item.label)}</button>`,
).join('');

const viewLoaders = {
  dashboard: loadDashboard,
  users: loadUsers,
  sessions: loadSessions,
  invite: loadInvite,
};

async function switchView(name) {
  try {
    await (viewLoaders[name] || (() => {}))();
  } catch (error) {
    toast(error.message, true);
    return;
  }
  if (!adminToken) {
    return; // 401 已跳回登录视图，不切换到未加载数据的空视图
  }
  showView(name);
}

els.nav.addEventListener('click', (event) => {
  const item = event.target.closest('.nav-item');
  if (!item) {
    return;
  }
  switchView(item.dataset.view);
});

/* ===== 登录 ===== */

els.loginForm.addEventListener('submit', async (event) => {
  event.preventDefault();
  const token = els.tokenInput.value.trim();
  if (!token) {
    showLoginError('请输入管理令牌');
    return;
  }
  adminToken = token;
  showLoginError('');
  try {
    await apiFetch('/stats');
  } catch (error) {
    adminToken = '';
    showLoginError(`登录失败：${error.message}`);
    return;
  }
  if (!adminToken) {
    return; // 401 已在 onAuthLost 处理
  }
  sessionStorage.setItem(TOKEN_STORAGE_KEY, adminToken);
  setStatus(true);
  try {
    await loadDashboard();
    showView('dashboard');
  } catch (error) {
    toast(`仪表盘加载失败：${error.message}`, true);
  }
});

els.logoutBtn.addEventListener('click', () => {
  adminToken = '';
  sessionStorage.removeItem(TOKEN_STORAGE_KEY);
  setStatus(false);
  showView('login');
});

/* ===== 仪表盘 ===== */

async function loadDashboard() {
  const [stats, config] = await Promise.all([apiFetch('/stats'), apiFetch('/config')]);
  if (!stats || !config) {
    return; // 401 已跳回登录视图
  }
  els.statsGrid.innerHTML = [
    ['总用户', stats.total_users],
    ['总设备', stats.total_devices],
    ['在线设备', stats.online_devices],
    ['活跃会话', stats.active_sessions],
  ]
    .map(
      ([label, value]) =>
        `<div class="stat-card"><div class="stat-value">${esc(value)}</div><div class="stat-label">${esc(label)}</div></div>`,
    )
    .join('');
  els.configTable.innerHTML = [
    ['注册模式', stats.registration_mode],
    ['HTTP 监听', config.bind],
    ['对外中继地址', config.public_relay_url || '（未显式配置，按内置中继自动推导）'],
    ['内置 Iroh 中继', config.embedded_relay_enabled ? '已启用' : '已禁用'],
    ['Web 主控端', config.web_dir_configured ? '已挂载 /web/' : '未挂载'],
  ]
    .map(
      ([label, value]) =>
        `<div class="kv-row"><div>${esc(label)}</div><div class="mono">${esc(String(value))}</div></div>`,
    )
    .join('');
}

/* ===== 用户管理 ===== */

async function loadUsers() {
  const data = await apiFetch('/users');
  if (!data) {
    return; // 401 已跳回登录视图
  }
  lastUsers = data.users;
  els.usersSubtitle.textContent = `共 ${data.users.length} 个账号`;
  renderUsersTable(data.users);
}

function renderUsersTable(users) {
  if (users.length === 0) {
    els.usersTable.innerHTML =
      '<tbody><tr><td colspan="6" class="table-empty">暂无账号</td></tr></tbody>';
    return;
  }
  els.usersTable.innerHTML = `
    <thead><tr>
      <th>用户名</th><th>受控主机</th><th>主控端</th><th>注册时间</th><th>状态</th><th>操作</th>
    </tr></thead>
    <tbody>${users
      .map(
        (user) => `
      <tr data-user-id="${esc(user.id)}">
        <td class="mono">${esc(user.username)}</td>
        <td>${user.device_count}</td>
        <td>${user.controller_count}</td>
        <td class="mono">${formatTime(user.created_at)}</td>
        <td><span class="badge ${user.disabled ? 'badge-danger' : 'badge-success'}">${user.disabled ? '已禁用' : '启用'}</span></td>
        <td class="row-actions">
          <button type="button" class="btn btn-sm" data-action="detail">详情</button>
          <button type="button" class="btn btn-sm ${user.disabled ? '' : 'btn-danger'}" data-action="toggle">${user.disabled ? '启用' : '禁用'}</button>
          <button type="button" class="btn btn-sm btn-danger" data-action="delete">删除</button>
        </td>
      </tr>`,
      )
      .join('')}</tbody>`;
}

els.userSearch.addEventListener('input', () => {
  const keyword = els.userSearch.value.trim().toLowerCase();
  renderUsersTable(lastUsers.filter((user) => user.username.toLowerCase().includes(keyword)));
});

els.usersTable.addEventListener('click', async (event) => {
  const button = event.target.closest('button[data-action]');
  if (!button) {
    return;
  }
  const row = button.closest('tr');
  const userId = row && row.dataset.userId;
  if (!userId) {
    return;
  }
  const user = lastUsers.find((entry) => entry.id === userId);
  button.disabled = true;
  try {
    if (button.dataset.action === 'detail') {
      await openUserDetail(userId);
    } else if (button.dataset.action === 'toggle') {
      await toggleUser(userId, !(user && user.disabled));
    } else if (button.dataset.action === 'delete') {
      await deleteUser(userId, user ? user.username : '');
    }
  } catch (error) {
    toast(error.message, true);
  } finally {
    button.disabled = false;
  }
});

async function toggleUser(userId, disabled) {
  const data = await apiFetch(`/users/${encodeURIComponent(userId)}`, {
    method: 'PATCH',
    body: JSON.stringify({ disabled }),
  });
  if (!data) {
    return; // 401 已跳回登录视图，不误报成功
  }
  toast(disabled ? '账号已禁用，其全部会话立即失效' : '账号已启用');
  await loadUsers();
}

async function deleteUser(userId, username) {
  const confirmed = window.confirm(
    `确定删除账号「${username}」吗？其名下全部设备与登录会话将一并清除，且不可恢复。`,
  );
  if (!confirmed) {
    return;
  }
  const data = await apiFetch(`/users/${encodeURIComponent(userId)}`, { method: 'DELETE' });
  if (!data) {
    return; // 401 已跳回登录视图，不误报已删除
  }
  toast('账号已删除');
  await loadUsers();
}

async function openUserDetail(userId) {
  const data = await apiFetch(`/users/${encodeURIComponent(userId)}`);
  if (!data) {
    return; // 401 已跳回登录视图
  }
  els.modal.dataset.userId = userId;
  els.modalBody.innerHTML = `
    <div class="form-row">
      <label class="field-label">用户名</label>
      <input id="modal-username" class="field mono" value="${esc(data.username)}" readonly />
    </div>
    <div class="form-row">
      <label class="check-row">
        <input id="modal-disabled" type="checkbox" ${data.disabled ? 'checked' : ''} />
        <span>禁用该账号（其全部会话立即失效）</span>
      </label>
    </div>
    <div class="form-row">
      <label class="field-label" for="modal-password">重置密码（留空则不修改，至少 8 个字符）</label>
      <input id="modal-password" class="field" type="password" autocomplete="off" />
    </div>
    <div class="form-row">
      <label class="field-label">名下设备（${data.devices.length}）</label>
      <div class="kv-table">${
        data.devices.length === 0
          ? '<div class="kv-row"><div>设备</div><div class="mono">—</div></div>'
          : data.devices
              .map(
                (device) => `
                <div class="kv-row">
                  <div>${esc(device.name)} <span class="badge ${device.online ? 'badge-success' : 'badge-muted'}">${device.online ? '在线' : '离线'}</span></div>
                  <div class="mono">${esc(device.os)} · ${esc(device.role)} · ${formatTime(device.last_seen_at)}</div>
                </div>`,
              )
              .join('')
      }</div>
    </div>
    <div class="action-row modal-actions">
      <button type="button" id="btn-modal-save" class="btn btn-primary">保存</button>
    </div>`;
  els.modal.hidden = false;
  document.getElementById('btn-modal-save').addEventListener('click', saveUserDetail);
}

async function saveUserDetail() {
  const userId = els.modal.dataset.userId;
  const current = lastUsers.find((user) => user.id === userId);
  const body = {};
  const disabled = document.getElementById('modal-disabled').checked;
  if (current && current.disabled !== disabled) {
    body.disabled = disabled;
  }
  const newPass = document.getElementById('modal-password').value;
  if (newPass.trim()) {
    body.password = newPass;
  }
  if (Object.keys(body).length === 0) {
    closeUserModal();
    toast('无变更');
    return;
  }
  // 写库成功后再关模态框；失败保持打开并提示错误，供用户修正后重试。
  try {
    const data = await apiFetch(`/users/${encodeURIComponent(userId)}`, {
      method: 'PATCH',
      body: JSON.stringify(body),
    });
    if (!data) {
      closeUserModal();
      return; // 401 已跳回登录视图，不误报已更新
    }
    closeUserModal();
    toast('账号已更新');
    await loadUsers();
  } catch (error) {
    toast(`保存失败：${error.message}`, true);
  }
}

function closeUserModal() {
  els.modal.hidden = true;
  els.modalBody.innerHTML = '';
}

document.getElementById('btn-modal-close').addEventListener('click', closeUserModal);
els.modal.addEventListener('click', (event) => {
  if (event.target === els.modal) {
    closeUserModal();
  }
});

/* ===== 活跃会话 ===== */

async function loadSessions() {
  const data = await apiFetch('/sessions');
  if (!data) {
    return; // 401 已跳回登录视图
  }
  els.sessionsTable.innerHTML =
    data.sessions.length === 0
      ? '<tbody><tr><td colspan="4" class="table-empty">当前无有效会话</td></tr></tbody>'
      : `<thead><tr>
          <th>账号</th><th>用户 ID</th><th>创建时间</th><th>过期时间</th>
        </tr></thead>
        <tbody>${data.sessions
          .map(
            (session) => `
          <tr>
            <td class="mono">${esc(session.username)}</td>
            <td class="mono">${esc(session.user_id)}</td>
            <td class="mono">${formatTime(session.created_at)}</td>
            <td class="mono">${formatTime(session.expires_at)}</td>
          </tr>`,
          )
          .join('')}</tbody>`;
}

/* ===== 邀请码管理 ===== */

async function loadInvite() {
  const config = await apiFetch('/config');
  if (!config) {
    return; // 401 已跳回登录视图
  }
  const inviteMode = config.registration_mode === 'invite';
  els.copyInviteBtn.disabled = !inviteMode;
  els.rotateInviteBtn.disabled = !inviteMode;
  if (!inviteMode) {
    els.inviteDisplay.value = '';
    els.inviteHint.textContent = '当前注册模式不是 invite，邀请码管理不可用。';
    return;
  }
  els.inviteHint.textContent = '重新生成后旧邀请码立即失效，已持有旧码的注册者需重新领取。';
  const data = await apiFetch('/invite-code');
  if (data) {
    els.inviteDisplay.value = data.invite_code;
  }
}

els.copyInviteBtn.addEventListener('click', async () => {
  const code = els.inviteDisplay.value;
  if (!code) {
    return;
  }
  // navigator.clipboard 仅安全上下文（HTTPS/localhost）可用；HTTP 局域网部署走选中文本 + execCommand 兜底。
  try {
    if (navigator.clipboard && window.isSecureContext) {
      await navigator.clipboard.writeText(code);
      toast('邀请码已复制');
      return;
    }
    els.inviteDisplay.select();
    if (document.execCommand('copy')) {
      toast('邀请码已复制');
    } else {
      toast('复制失败，请手动选中复制', true);
    }
  } catch {
    toast('复制失败，请手动选中复制', true);
  }
});

els.rotateInviteBtn.addEventListener('click', async () => {
  if (els.rotateInviteBtn.disabled) {
    return;
  }
  const confirmed = window.confirm('确认重新生成邀请码？旧邀请码将立即失效。');
  if (!confirmed) {
    return;
  }
  els.rotateInviteBtn.disabled = true;
  try {
    const data = await apiFetch('/invite-code/rotate', { method: 'POST' });
    if (!data) {
      return; // 401 已跳回登录视图，不对空值取属性
    }
    els.inviteDisplay.value = data.invite_code;
    toast('邀请码已重新生成');
  } catch (error) {
    toast(`重新生成失败：${error.message}`, true);
  } finally {
    els.rotateInviteBtn.disabled = false;
  }
});

/* ===== 初始化：恢复已保存的管理令牌 ===== */

(function init() {
  const saved = sessionStorage.getItem(TOKEN_STORAGE_KEY);
  if (!saved) {
    return;
  }
  adminToken = saved;
  apiFetch('/stats')
    .then(() => {
      if (!adminToken) {
        return; // 401 已跳回登录
      }
      setStatus(true);
      return loadDashboard();
    })
    .then(() => {
      if (adminToken) {
        showView('dashboard');
      }
    })
    .catch(() => {
      /* 令牌失效或管理功能异常时停留登录页，重新输入即可 */
    });
})();
