#!/usr/bin/env python3
# @author kongweiguang
"""按约定式提交生成 nnDesk Web GitHub Release 发布说明（Markdown）。

设计原因：直接从 `main` 分支打标签发布时，GitHub 默认自动说明无法收集非 PR 提交；
沿用 nnDesk 家族统一的分节结构（新功能 / 改进 / 修复）、静态产物清单与校验说明，
确保每个版本发布页均包含准确变更与 `nndesk-server --web-dir` 部署指引。
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path

REPOSITORY_SLUG = "kongweiguang/nndesk-web"

SECTION_ORDER = ("新功能", "改进", "修复")

CATEGORY_BY_TYPE = {
    "feat": "新功能",
    "fix": "修复",
    "perf": "改进",
    "refactor": "改进",
    "docs": "改进",
    "build": "改进",
    "test": "改进",
    "ci": "改进",
    "style": "改进",
    "revert": "改进",
}

SUBJECT_PATTERN = re.compile(r"^(?P<type>[a-z]+)(?:\([^)]*\))?!?:\s*(?P<summary>\S.*)$")
FALLBACK_SECTION = "改进"

NOTICE_LINES = (
    "### 部署与校验说明",
    "",
    "- 压缩包内含已预构建的纯静态前端与 WASM 产物（含内容哈希缓存标记 `BUILD_ID`）、`README.md` 与 `LICENSE`。",
    "- 解压后可直接配合 `nndesk-server --web-dir <解压目录>` 启用同源浏览器主控端，无需本机安装 Rust 或构建工具链。",
    "- 下载后请使用 `SHA256SUMS.txt` 校验归档完整性。",
    "- nnDesk Web 采用 `GPL-3.0-or-later` 开源协议，配套桌面端 [nnDesk](https://github.com/kongweiguang/nndesk)、自建服务端 [nnDesk Server](https://github.com/kongweiguang/nndesk-server) 与移动端 [nnDesk Mobile](https://github.com/kongweiguang/nndesk-mobile)。",
)


def classify(subject: str) -> tuple[str, str] | None:
    """将单条提交标题映射为 `(分节, 摘要)`；返回 None 表示 chore 杂务不进入发布说明。"""
    trimmed = subject.strip()
    if not trimmed:
        return None
    match = SUBJECT_PATTERN.match(trimmed)
    if match is None:
        return (FALLBACK_SECTION, trimmed)
    section = CATEGORY_BY_TYPE.get(match.group("type"))
    if section is None:
        return None
    return (section, match.group("summary").strip())


def collect_sections(subjects: list[str]) -> dict[str, list[str]]:
    """按分节聚合提交摘要并按首次出现顺序去重。"""
    sections: dict[str, list[str]] = {section: [] for section in SECTION_ORDER}
    for subject in subjects:
        classified = classify(subject)
        if classified is None:
            continue
        section, summary = classified
        entries = sections.setdefault(section, [])
        if summary not in entries:
            entries.append(summary)
    return sections


def render_download_section(tag: str) -> list[str]:
    """生成对应版本标签的静态分发归档与校验清单。"""
    return [
        "### 下载与校验",
        "",
        f"- **Linux / macOS 静态包**：`nndesk-web-{tag}-dist.tar.gz`",
        f"- **Windows 静态包**：`nndesk-web-{tag}-dist.zip`",
        "- **校验清单**：`SHA256SUMS.txt`",
    ]


def render_markdown(
    tag: str,
    version: str,
    sections: dict[str, list[str]],
    source_commit: str,
    previous_tag: str | None = None,
    extra_notes: str = "",
) -> str:
    """渲染完整的 GitHub Release Markdown 正文。"""
    prerelease = "-" in version
    lines = [f"## nnDesk Web {tag}", ""]
    if prerelease:
        lines.append(
            "这是 nnDesk Web 预发布测试版本，提供零安装浏览器远控（Rust/WASM + Iroh 1.5 Relay QUIC + WebRTC P2P + WebCodecs 硬解）。"
        )
    else:
        lines.append(
            "nnDesk 零安装浏览器主控端，基于纯 Rust/WASM、Iroh 1.5 Relay QUIC、WebRTC P2P 升级与 WebCodecs 硬件解码，配合 nnDesk Server 开箱即用。"
        )

    cleaned_extra = extra_notes.strip()
    if cleaned_extra:
        lines.extend(["", cleaned_extra])

    populated = [section for section in SECTION_ORDER if sections.get(section)]
    if populated:
        for section in populated:
            lines.extend(["", f"### {section}", ""])
            lines.extend(f"- {entry}" for entry in sections[section])
    elif not cleaned_extra:
        lines.extend(["", "本次发布主要包含版本维护与构建更新。"])

    lines.extend(["", *render_download_section(tag), "", *NOTICE_LINES])

    footer: list[str] = []
    if previous_tag:
        footer.append(
            f"**Full Changelog**: https://github.com/{REPOSITORY_SLUG}/compare/{previous_tag}...{tag}"
        )
    footer.append(f"提交：`{source_commit}`")
    lines.extend(["", *footer])
    return "\n".join(lines) + "\n"


def _git(arguments: list[str], repository: Path) -> subprocess.CompletedProcess[str]:
    """以 UTF-8 解码执行 git 命令，防止 Windows 默认编码破坏中文提交标题。"""
    return subprocess.run(
        ["git", *arguments],
        cwd=repository,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )


def resolve_previous_tag(tag: str, repository: Path) -> str | None:
    """定位当前标签之前最近的一个 `v*` 发布标签；首个版本返回 None。"""
    result = _git(
        ["describe", "--tags", "--abbrev=0", "--match", "v*", f"{tag}^"],
        repository,
    )
    if result.returncode != 0:
        return None
    return result.stdout.strip() or None


def collect_subjects(tag: str, previous_tag: str | None, repository: Path) -> list[str]:
    """读取当前发布区间内的非合并提交标题。"""
    revision = f"{previous_tag}..{tag}" if previous_tag else tag
    result = _git(["log", "--no-merges", "--pretty=format:%s", revision], repository)
    if result.returncode != 0:
        raise SystemExit(f"git log failed for {revision}: {result.stderr.strip()}")
    return [line for line in result.stdout.splitlines() if line.strip()]


def resolve_commit(tag: str, repository: Path) -> str:
    """解析发布标签指向的完整提交哈希。"""
    result = _git(["rev-parse", f"{tag}^{{commit}}"], repository)
    if result.returncode != 0:
        raise SystemExit(f"git rev-parse failed for {tag}: {result.stderr.strip()}")
    return result.stdout.strip()


def build_notes(
    tag: str,
    version: str,
    repository: Path,
    extra_notes: str = "",
) -> str:
    """基于仓库提交历史生成完整发布说明。"""
    previous_tag = resolve_previous_tag(tag, repository)
    subjects = collect_subjects(tag, previous_tag, repository)
    sections = collect_sections(subjects)
    source_commit = resolve_commit(tag, repository)
    return render_markdown(
        tag=tag,
        version=version,
        sections=sections,
        source_commit=source_commit,
        previous_tag=previous_tag,
        extra_notes=extra_notes,
    )


def main(argv: list[str] | None = None) -> int:
    """命令行入口。"""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", required=True, help="Release tag, e.g. v0.1.11")
    parser.add_argument("--version", help="SemVer version; defaults to tag without leading 'v'")
    parser.add_argument("--repository", default=".", help="Git repository root")
    parser.add_argument("--extra-notes", default="", help="Optional extra Markdown notes")
    parser.add_argument("--out", help="Output path for Markdown release notes")
    arguments = parser.parse_args(argv)

    repository = Path(arguments.repository).resolve()
    version = arguments.version or arguments.tag.lstrip("v")
    markdown = build_notes(
        tag=arguments.tag,
        version=version,
        repository=repository,
        extra_notes=arguments.extra_notes,
    )
    if arguments.out:
        output = Path(arguments.out)
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(markdown, encoding="utf-8", newline="\n")
    else:
        sys.stdout.write(markdown)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
