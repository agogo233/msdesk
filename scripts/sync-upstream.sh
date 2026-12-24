#!/usr/bin/env bash
# @author kongweiguang
#
# msdesk 四仓聚合仓库：从上游同步最新代码。
#   - 只做 git 静态操作，不编译、不推送。
#   - 根（桌面）走 cherry-pick 逐提交（merge 提交用 -m 1 尝试，空 diff 自动跳过）；
#     server/、mobile/、web/ 走 git subtree pull --squash（subtree 内部自管 split 点，天然幂等）。
#   - 增量以仓库内 scripts/sync-upstream.state 记录的「上次同步点」为基准
#     （cherry-pick 改写 SHA，不能用 main..upstream 计算，否则旧提交会重复重列）。
#     状态文件随同步结果一并提交，保证任意 clone 都能续接；缺失时须先 --init。
#   - 冲突时自动暂停并保留现场，输出处理指引；无冲突的致命错误自动回滚到备份分支。
#
# 用法: scripts/sync-upstream.sh [--init]
#   --init: 仅抓取并记录当前各上游 main 为基线（不同步旧历史），用于首次接入。
# 前提: 分支为 main，工作区干净（状态文件改动除外）；建议先确认 4 个上游 remote 可 fetch。
#
# 注意：此处不用 `set -e`，而是用 `if ! git ...` 手动捕获 cherry-pick / subtree 的失败，
#       以便区分「冲突（交人工）」与「致命错误（回滚）」两种路径。

set -uo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BRANCH="main"
# 各 remote 上次同步点（上游真实 SHA，纯文本 key=sha，每行一条）。
# 放在仓库内并随同步结果提交：每个根提交成功后立即持久化，中途停止不丢进度，重跑自动续接。
STATE_FILE="$REPO_ROOT/scripts/sync-upstream.state"

# 上游远程映射：名称 -> URL；prefix 为子目录（空串表示根=桌面）
declare -A REMOTE_URL=(
  [kwg-nndesk]="https://github.com/kongweiguang/nndesk.git"
  [kwg-nndesk-server]="https://github.com/kongweiguang/nndesk-server.git"
  [kwg-nndesk-mobile]="https://github.com/kongweiguang/nndesk-mobile.git"
  [kwg-nndesk-web]="https://github.com/kongweiguang/nndesk-web.git"
)
declare -A REMOTE_PREFIX=(
  [kwg-nndesk]=""
  [kwg-nndesk-server]="server"
  [kwg-nndesk-mobile]="mobile"
  [kwg-nndesk-web]="web"
)

log() { printf '[sync] %s\n' "$*"; }
die() { printf '[sync] ERROR: %s\n' "$*" >&2; exit 1; }

INIT=0
case "${1:-}" in
  "") ;;
  --init) INIT=1 ;;
  *) die "未知参数: $1（仅支持 --init）" ;;
esac

# mapfile / declare -A 需要 bash 4+
(( BASH_VERSINFO[0] >= 4 )) || die "需要 bash 4+（当前 $BASH_VERSION）"

# 状态以内存为准（运行期间不改动工作区，避免弄脏工作区导致 git merge/subtree 拒绝）；
# 仅在同步全部成功后由 save_state 一次性落盘。
declare -A STATE=()
STATE_DIRTY=0

# 载入状态文件到内存
load_state() {
  local k v
  [[ -f "$STATE_FILE" ]] || return 0
  while IFS='=' read -r k v; do
    [[ -n "$k" ]] && STATE["$k"]="$v"
  done < "$STATE_FILE"
}

# 读取某 remote 上次同步点；无记录输出空串
get_state() { printf '%s' "${STATE[$1]:-}"; }

# 更新内存中的同步点（上游真实 SHA）
set_state() { STATE["$1"]="$2"; STATE_DIRTY=1; }

# 将内存状态落到状态文件（按 key 排序，仅在有变更时写）
save_state() {
  local k tmp="${STATE_FILE}.tmp"
  [[ "$STATE_DIRTY" -eq 1 ]] || return 0
  : > "$tmp"
  while IFS= read -r k; do
    printf '%s=%s\n' "$k" "${STATE[$k]}" >> "$tmp"
  done < <(printf '%s\n' "${!STATE[@]}" | LC_ALL=C sort)
  mv "$tmp" "$STATE_FILE"
  STATE_DIRTY=0
}

# 以状态文件为基准，输出该 remote 的新提交（旧->新）
list_new_commits() {
  local name="$1" base
  base="$(get_state "$name")"
  [[ -n "$base" ]] || die "状态文件缺少 $name 基线，请先运行 scripts/sync-upstream.sh --init"
  git rev-list --reverse "$base..$name/main"
}

# 该上游提交是否已应用（-x 写入的 cherry-pick 溯源 trailer）
is_applied() {
  local sha="$1"
  [[ -n "$(git log --fixed-strings --grep="(cherry picked from commit $sha)" --format=%H -n1 HEAD)" ]]
}

# 工作区是否有改动（可选仅统计已跟踪文件；统一排除状态文件）
worktree_dirty() {
  local untracked_flag="${1:-}"
  if [[ "$untracked_flag" == "tracked-only" ]]; then
    [[ -n "$(git status --porcelain --untracked-files=no -- . ':(exclude)scripts/sync-upstream.state')" ]]
  else
    [[ -n "$(git status --porcelain -- . ':(exclude)scripts/sync-upstream.state')" ]]
  fi
}

# 是否为 merge 提交（提交自身 + 2 个及以上父）
is_merge() {
  local -a p
  read -r -a p <<< "$(git rev-list --parents -n1 "$1")"
  [[ "${#p[@]}" -ge 3 ]]
}

# 处理 cherry-pick 失败：冲突交人工暂停；空提交（内容已应用）跳过并推进基线；其余回滚
handle_pick_failure() {
  local sha="$1"
  if git diff --name-only --diff-filter=U | grep -q .; then
    pause_on_conflict
  fi
  # 空提交判定：CHERRY_PICK_HEAD 存在且工作区（含未跟踪）除状态文件外完全干净
  if git rev-parse --verify CHERRY_PICK_HEAD >/dev/null 2>&1 && ! worktree_dirty; then
    log "  提交为空（改动已应用），跳过并推进基线"
    if git cherry-pick --skip >/dev/null 2>&1 || git cherry-pick --quit >/dev/null 2>&1; then
      return 0
    fi
    log "  空提交清理失败，回滚"
    rollback
  fi
  log "cherry-pick 失败且无未解决冲突，回滚"
  rollback
}

cd "$REPO_ROOT"
[[ -d .git ]] || die "必须在 msdesk 仓库内运行（当前: $REPO_ROOT）"
[[ "$(git branch --show-current)" == "$BRANCH" ]] || die "当前分支必须是 $BRANCH（实际: $(git branch --show-current)）"
# 仅检查已跟踪文件改动（忽略未跟踪文件，含本脚本自身，及本脚本维护的状态文件）；
# merge/cherry-pick 若与未跟踪文件同名冲突，git 会自动拒绝覆盖，因此忽略未跟踪文件是安全的。
! worktree_dirty tracked-only || die "工作区有已跟踪文件改动，请先提交或 stash"
if [[ "$INIT" -eq 0 && ! -f "$STATE_FILE" ]]; then
  die "状态文件 $STATE_FILE 缺失；首次使用请运行 scripts/sync-upstream.sh --init"
fi
load_state

# 1. 补配缺失的上游 remotes，并校验已有 remote 的 URL 未漂移
for name in "${!REMOTE_URL[@]}"; do
  if git remote get-url "$name" >/dev/null 2>&1; then
    [[ "$(git remote get-url "$name")" == "${REMOTE_URL[$name]}" ]] || die "remote $name URL 漂移: $(git remote get-url "$name") != ${REMOTE_URL[$name]}"
  else
    git remote add "$name" "${REMOTE_URL[$name]}"
    log "添加 remote $name -> ${REMOTE_URL[$name]}"
  fi
done
log "上游 remotes: $(git remote | grep -c '^kwg-') 个"

# 2. fetch
log "git fetch --all --prune"
git fetch --all --prune || die "fetch 失败"

if [[ "$INIT" -eq 1 ]]; then
  if [[ -f "$STATE_FILE" ]] && grep -qE '=.+' "$STATE_FILE"; then
    die "已存在非空状态文件 $STATE_FILE；如确需重置基线，请先手动删除（--init 会跳过未同步历史）"
  fi
  for name in "${!REMOTE_URL[@]}"; do
    sha="$(git rev-parse "$name/main" 2>/dev/null)" || die "无法解析 $name/main，请检查 fetch 结果"
    [[ -n "$sha" ]] || die "$name/main 为空，无法写入基线"
    set_state "$name" "$sha"
  done
  save_state
  log "--init 基线已记录到 $STATE_FILE（未同步历史，后续运行从此基线增量同步）"
  log "请提交状态文件: git add scripts/sync-upstream.state"
  cat "$STATE_FILE"
  exit 0
fi

# 3. 备份分支
stamp="$(date +%Y%m%d%H%M%S)"
BACKUP="backup/sync-$stamp"
git branch "$BACKUP" || die "创建备份分支失败：$BACKUP 已存在（同秒重复运行？）"
log "备份分支: $BACKUP"

rollback() {
  log "回滚到 $BACKUP ..."
  git cherry-pick --abort >/dev/null 2>&1 || true
  git merge --abort >/dev/null 2>&1 || true
  git reset --hard "$BACKUP"
  log "已回滚到 $BACKUP（状态文件未落盘无需恢复；未跟踪文件可能残留，请 git status 检查）"
  exit 1
}

# 存在未解决冲突则暂停（保留现场交人工处理），无冲突则返回 1（调用方继续回滚）
pause_on_conflict() {
  if git diff --name-only --diff-filter=U | grep -q .; then
    log "== 存在未解决冲突，暂停 =="
    git status --short | grep '^[UDA][UDA]' || true
    log "处理指引（按文件性质选择）："
    log "  * 结构/CI/端口/禁用自更新(保留msdesk): git checkout --ours <文件> && git add <文件>"
    log "  * 版本号/上游新特性(采纳上游):         git checkout --theirs <文件> && git add <文件>"
    log "  * 混合(路径改写+上游改动):              人工编辑后 git add <文件>"
    log "  完成后: 若正在 cherry-pick -> git cherry-pick --continue"
    log "          若正在 subtree/merge: MERGE_HEAD 存在 -> git merge --continue；否则 -> git commit"
    log "  放弃本次同步 -> git cherry-pick --abort 或 git merge --abort，再 git reset --hard $BACKUP"
    log "  处理完毕后请重跑本脚本，以推进状态基线并继续剩余提交"
    exit 2
  fi
  return 1
}

# 4. 根（桌面）：cherry-pick 上游新提交（增量以状态文件为基准）
log "== 步骤 1/4: 根(桌面) 同步 kwg-nndesk/main =="
ROOT_LIST="$(list_new_commits kwg-nndesk)" || exit 1
if [[ -z "$ROOT_LIST" ]]; then
  log "根无上游增量，跳过"
else
  mapfile -t ROOT_COMMITS <<< "$ROOT_LIST"
  log "根上游新提交 ${#ROOT_COMMITS[@]} 个（增量基准: $(get_state kwg-nndesk)）:"
  for sha in "${ROOT_COMMITS[@]}"; do
    tag=""; is_merge "$sha" && tag=" [merge, -m 1]"
    log "  $(git log -1 --format='%h %s' "$sha")$tag"
  done
  for sha in "${ROOT_COMMITS[@]}"; do
    if is_applied "$sha"; then
      log "跳过已应用: $(git log -1 --format='%h %s' "$sha")"
      set_state kwg-nndesk "$sha"
      continue
    fi
    if is_merge "$sha"; then
      log "merge cherry-pick -m 1: $(git log -1 --format='%h %s' "$sha")"
      git cherry-pick -m 1 -x "$sha" >/dev/null 2>&1 || handle_pick_failure "$sha"
    else
      log "cherry-pick: $(git log -1 --format='%h %s' "$sha")"
      git cherry-pick -x "$sha" >/dev/null 2>&1 || handle_pick_failure "$sha"
    fi
    set_state kwg-nndesk "$sha"
    log "  -> $(git rev-parse --short HEAD)"
  done
fi

# 5-7. 子目录：subtree squash pull（从 REMOTE_PREFIX 非空前缀派生）
for name in "${!REMOTE_PREFIX[@]}"; do
  prefix="${REMOTE_PREFIX[$name]}"
  [[ -n "$prefix" ]] || continue
  log "== 同步 $prefix/ 来自 $name =="
  if ! git subtree pull --prefix="$prefix" "$name" main --squash >/dev/null 2>&1; then
    pause_on_conflict
    log "subtree pull($prefix) 失败且无未解决冲突，回滚"
    rollback
  fi
  set_state "$name" "$(git rev-parse "$name/main")"
done

# 8. 改写清理与断言：统一 CI 到根，删除被 subtree 带回的子 .github
log "== 改写清理与断言 =="
for p in server mobile web; do
  if [[ -d "$p/.github" ]]; then
    rm -rf "$p/.github"
    log "删除被上游带回的 $p/.github（统一在根 .github/workflows/）"
  fi
done

ok=1
grep -Fq 'path = "../crates/' web/Cargo.toml 2>/dev/null || { log "警告: web/Cargo.toml 相对路径应为 ../crates/*（需人工核对）"; ok=0; }
grep -Fq 'path = "../../crates/' mobile/rust/Cargo.toml 2>/dev/null || { log "警告: mobile/rust/Cargo.toml 相对路径应为 ../../crates/*（需人工核对）"; ok=0; }
grep -Fq '"server"' Cargo.toml 2>/dev/null && grep -Fq '"mobile"' Cargo.toml 2>/dev/null && grep -Fq '"web"' Cargo.toml 2>/dev/null || { log "警告: 根 Cargo.toml 应保留 exclude=[server,mobile,web]"; ok=0; }

# 9. 落盘状态并汇总
save_state
log "== 同步完成 =="
git log --oneline -8
log "状态文件已更新，请与同步结果一并提交: $STATE_FILE"
log "剩余人工核对项:"
log "  * 上游子 .github 的 CI 逻辑变更需迁移到根 .github/workflows/（ci-server.yml/ci-web.yml 等）"
log "  * Cargo.lock 若与 Cargo.toml 不一致，采纳上游 lock 或 CI 上 cargo update"
[[ "$ok" -eq 1 ]] && log "改写断言全部通过" || log "改写断言有警告，见上"
log "验证（本地仅静态审查，禁编译）:"
log "  根:     cargo --locked run -p xtask -- ci"
log "  server: cargo fmt --all -- --check && cargo clippy --locked --all-targets -- -D warnings && cargo test --locked"
log "  mobile: (cd mobile/rust && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace)"
log "  web:    (cd web && cargo clippy --locked --all-targets -- -D warnings && cargo clippy --locked --target wasm32-unknown-unknown -- -D warnings && cargo test --locked)"
