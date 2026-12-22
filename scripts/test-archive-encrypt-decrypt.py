#!/usr/bin/env python3
# @author kongweiguang
"""针对发布产物 7z AES 加密流程的自动化自检：

在临时目录构造一个样例归档，用与 CI 相同的 7z 参数（-t7z -mhe=on -mem=AES256）加密，
再解密并逐字节比对，同时校验错误密码必须失败（fail-closed）。
需要 `7z`（p7zip-full / 7-Zip）可用；仅使用临时目录，绝不触碰真实 secret 或仓库文件。
"""

from __future__ import annotations

import hashlib
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

PASSWORD = "test-archive-password-2026"
ARCHIVE_NAME = "nndesk-v0.1.2-windows-x86_64-setup.exe"
PAYLOAD = b"nnDesk test payload\x00\x01\x02\xff" * 1024


def _sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _require_7z() -> str:
    path = shutil.which("7z") or shutil.which("7zz")
    if path is None:
        raise SystemExit("未找到 7z/7zz 命令，请安装 p7zip-full（Linux）或 7-Zip（Windows/macOS）")
    return path


def _encrypt(seven_zip: str, src: Path, out: Path, password: str) -> None:
    subprocess.run(
        [seven_zip, "a", "-t7z", "-mhe=on", "-mem=AES256", f"-p{password}", str(out), str(src)],
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )


def _decrypt(seven_zip: str, archive: Path, out_dir: Path, password: str) -> None:
    subprocess.run(
        [seven_zip, "x", "-y", f"-p{password}", f"-o{out_dir}", str(archive)],
        check=True,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )


def main() -> int:
    seven_zip = _require_7z()
    with tempfile.TemporaryDirectory(prefix="nndesk-7z-test-") as tmp_raw:
        tmp = Path(tmp_raw)
        staging = tmp / "staging"
        staging.mkdir()
        src = staging / ARCHIVE_NAME
        src.write_bytes(PAYLOAD)
        enc = tmp / f"{ARCHIVE_NAME}.7z"
        _encrypt(seven_zip, src, enc, PASSWORD)

        if not enc.exists():
            raise SystemExit("加密失败：未生成 .7z 文件")

        # 错误密码必须失败（fail-closed 校验）
        try:
            _decrypt(seven_zip, enc, tmp / "wrong", "wrong-password")
        except subprocess.CalledProcessError:
            pass
        else:
            raise SystemExit("错误密码竟解密成功，fail-closed 校验失败")

        out_dir = tmp / "out"
        _decrypt(seven_zip, enc, out_dir, PASSWORD)
        restored = out_dir / ARCHIVE_NAME
        if not restored.exists():
            raise SystemExit("解密后未找到原始归档")
        restored_bytes = restored.read_bytes()
        if restored_bytes != PAYLOAD:
            raise SystemExit("解密结果与原始内容不一致")
        if _sha256(restored_bytes) != _sha256(PAYLOAD):
            raise SystemExit("解密结果 SHA-256 不一致")

        print(f"7z AES 往返加解密自检通过：{ARCHIVE_NAME} -> {enc.name} ({len(PAYLOAD)} bytes)")
        return 0


if __name__ == "__main__":
    sys.exit(main())
