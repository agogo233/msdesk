#!/usr/bin/env python3
# @author kongweiguang
"""针对 nndesk-web/scripts/generate-release-notes.py 的自动化自检。"""

from __future__ import annotations

import importlib.util
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "scripts" / "generate-release-notes.py"

spec = importlib.util.spec_from_file_location("web_generate_release_notes", SCRIPT)
assert spec is not None and spec.loader is not None
notes_mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(notes_mod)


def _git(repo: Path, *args: str) -> None:
    """在测试临时仓库执行 git 命令并固定提交者身份。"""
    subprocess.run(
        [
            "git",
            "-c",
            "user.name=Test User",
            "-c",
            "user.email=test@example.com",
            *args,
        ],
        cwd=repo,
        check=True,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        encoding="utf-8",
    )


def main() -> None:
    """验证分类、过滤 chore、首次发版与跨标签发布说明渲染。"""
    assert notes_mod.classify("feat(web-core): 构建零C依赖WASM核心") == (
        "新功能",
        "构建零C依赖WASM核心",
    )
    assert notes_mod.classify("fix(web): 根治错误信封解析") == (
        "修复",
        "根治错误信封解析",
    )
    assert notes_mod.classify("chore(release): 升级版本号至 0.1.11") is None

    with tempfile.TemporaryDirectory(prefix="nndesk-web-notes-test-") as tmp:
        repo = Path(tmp) / "repo"
        repo.mkdir()
        _git(repo, "init")
        (repo / "README.md").write_text("init\n", encoding="utf-8")
        _git(repo, "add", "README.md")
        _git(repo, "commit", "-m", "feat(web-core): 构建零C依赖WASM核心")
        (repo / "README.md").write_text("fix\n", encoding="utf-8")
        _git(repo, "add", "README.md")
        _git(repo, "commit", "-m", "fix(web): 根治快按Ctrl+V退化")
        (repo / "README.md").write_text("release\n", encoding="utf-8")
        _git(repo, "add", "README.md")
        _git(repo, "commit", "-m", "chore(release): 升级版本号至 0.1.11")
        _git(repo, "tag", "v0.1.11")

        out = Path(tmp) / "release-notes.md"
        subprocess.run(
            [
                sys.executable,
                str(SCRIPT),
                "--tag",
                "v0.1.11",
                "--repository",
                str(repo),
                "--out",
                str(out),
            ],
            check=True,
        )
        markdown = out.read_text(encoding="utf-8")
        assert "## nnDesk Web v0.1.11" in markdown
        assert "### 新功能\n\n- 构建零C依赖WASM核心" in markdown
        assert "### 修复\n\n- 根治快按Ctrl+V退化" in markdown
        assert "升级版本号" not in markdown
        assert "nndesk-web-v0.1.11-dist.tar.gz" in markdown
        assert "nndesk-web-v0.1.11-dist.zip" in markdown

    print("nndesk-web generate-release-notes.py self-tests passed.")


if __name__ == "__main__":
    main()
