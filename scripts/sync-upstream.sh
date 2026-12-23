#!/usr/bin/env bash
# @author kongweiguang
#
# msdesk 四仓聚合仓库：从上游同步最新代码。
#   - 只做 git 静态操作，不编译、不推送。
#   - 根（桌面）走 cherry-pick 逐提交；server/、mobile/、web/ 走 git subtree pull --squash。
#   - 冲突时自动暂停并保留现场，输出处理指引；无冲突的致命错误自动回滚到备份分支。
#
# 用法: scripts/sync-upstream.sh
# 前提: 分支为 main，工作区干净；建议先确认 4 个上游 remote 可 fetch。
#
# 注意：此处不用 `set -e`，而是用 `if ! git ...` 手动捕获 cherry-pick / subtree 的失败，
#       以便区分「冲突（交人工）」与「致命错误（回滚）」两种路径。

set -uo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BRANCH="main"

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

# mapfile / declare -A 需要 bash 4+
(( BASH_VERSINFO[0] >= 4 )) || die "需要 bash 4+（当前 $BASH_VERSION）"

cd "$REPO_ROOT"
[[ -d .git ]] || die "必须在 msdesk 仓库内运行（当前: $REPO_ROOT）"
[[ "$(git branch --show-current)" == "$BRANCH" ]] || die "当前分支必须是 $BRANCH（实际: $(git branch --show-current)）"
# 仅检查已跟踪文件改动（忽略未跟踪文件，含本脚本自身）；merge/cherry-pick 若与未跟踪
# 文件同名冲突，git 会自动拒绝覆盖，因此忽略未跟踪文件是安全的。
[[ -z "$(git status --porcelain --untracked-files=no)" ]] || die "工作区有已跟踪文件改动，请先提交或 stash"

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
  log "已回滚到 $BACKUP"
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
    log "          若正在 subtree/merge -> git merge --continue"
    log "  放弃本次同步 -> git cherry-pick --abort 或 git merge --abort，再 git reset --hard $BACKUP"
    exit 2
  fi
  return 1
}

# 4. 根（桌面）：cherry-pick 上游领先提交
log "== 步骤 1/4: 根(桌面) 同步 kwg-nndesk/main =="
git rev-list --reverse main..kwg-nndesk/main >/dev/null 2>&1 || die "无法读取 kwg-nndesk/main"
mapfile -t ROOT_COMMITS < <(git rev-list --reverse main..kwg-nndesk/main)
if [[ "${#ROOT_COMMITS[@]}" -eq 0 ]]; then
  log "根无上游增量，跳过"
else
  log "根上游领先 ${#ROOT_COMMITS[@]} 提交:"
  for sha in "${ROOT_COMMITS[@]}"; do
    log "  $(git log -1 --format='%h %s' "$sha")"
  done
  for sha in "${ROOT_COMMITS[@]}"; do
    log "cherry-pick $(git log -1 --format='%h %s' "$sha")"
    if ! git cherry-pick "$sha" >/dev/null 2>&1; then
      pause_on_conflict
      log "cherry-pick 失败且无未解决冲突，回滚"
      rollback
    fi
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

# 9. 汇总
log "== 同步完成 =="
git log --oneline -8
log "剩余人工核对项:"
log "  * 上游子 .github 的 CI 逻辑变更需迁移到根 .github/workflows/（ci-server.yml/ci-web.yml 等）"
log "  * Cargo.lock 若与 Cargo.toml 不一致，采纳上游 lock 或 CI 上 cargo update"
[[ "$ok" -eq 1 ]] && log "改写断言全部通过" || log "改写断言有警告，见上"
log "验证（本地仅静态审查，禁编译）:"
log "  根:     cargo --locked run -p xtask -- ci"
log "  server: cargo fmt --all -- --check && cargo clippy --locked --all-targets -- -D warnings && cargo test --locked"
log "  mobile: (cd mobile/rust && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace)"
log "  web:    (cd web && cargo clippy --locked --all-targets -- -D warnings && cargo clippy --locked --target wasm32-unknown-unknown -- -D warnings && cargo test --locked)"
