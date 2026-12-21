"""Build the native LingKong Web bundle, or package four prebuilt binaries (Python 3.10+)."""
import argparse
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import zipfile

CLIENT = Path(__file__).resolve().parents[1]
PLATFORMS = ("windows-x64", "linux-x64", "linux-arm64", "termux-arm64")
BINARIES = ("lingkongd", "lingkong-cli", "lingkong-mcp", "lingkong-ssh")


def native_platform() -> str:
    arch = platform.machine().lower()
    arch = {"amd64": "x64", "x86_64": "x64", "aarch64": "arm64"}.get(arch, arch)
    system = platform.system().lower()
    if (sys.platform == "android" or "TERMUX_VERSION" in os.environ
            or "/com.termux/" in os.environ.get("PREFIX", "")):
        system = "termux"
    return f"{system}-{arch}"


def build() -> Path:
    pnpm = shutil.which("pnpm")
    if not pnpm:
        raise SystemExit("pnpm is required. Install dependencies in client first.")
    subprocess.run([pnpm, "run", "build:web"], cwd=CLIENT, check=True)
    if not (CLIENT / "dist-web" / "web.html").is_file():
        raise SystemExit("Missing Web entry point after build.")

    # Cargo's artifact paths respect custom target directories and native triples.
    result = subprocess.run([
        "cargo", "build", "--locked", "--release", "-p", "lingkong-daemon",
        "-p", "lingkong-cli", "-p", "lingkong-mcp", "--message-format=json-render-diagnostics",
    ], cwd=CLIENT, check=True, stdout=subprocess.PIPE)
    built = {}
    for line in result.stdout.splitlines():
        msg = json.loads(line)
        if msg.get("reason") == "compiler-artifact" and msg.get("executable"):
            built[msg["target"]["name"]] = Path(msg["executable"])
    if not all(name in built for name in BINARIES[:-1]):
        raise SystemExit("Cargo did not produce all required executables.")
    directory = built["lingkongd"].parent
    if any(built[name].parent != directory for name in BINARIES[:-1]):
        raise SystemExit("Expected a common output directory for all Rust binaries.")
    helper = directory / ("lingkong-ssh.exe" if os.name == "nt" else "lingkong-ssh")
    subprocess.run([
        "go", "-C", "ssh", "build", "-mod=readonly", "-buildvcs=false",
        "-trimpath", "-ldflags", "-s -w", "-o", str(helper), ".",
    ], cwd=CLIENT, check=True)
    return directory


def check_binary(path: Path, target: str) -> None:
    if path.is_symlink() or not path.is_file():
        raise SystemExit(f"Missing regular executable: {path.name}")
    with path.open("rb") as f:
        header = f.read(64)
        if target == "windows-x64":
            f.seek(int.from_bytes(header[60:64], "little"))
            valid = header[:2] == b"MZ" and f.read(6) == b"PE\0\0\x64\x86"
        else:
            # ELF64, little endian, e_machine = x86-64 or AArch64.
            machine = 62 if target == "linux-x64" else 183
            valid = (header[:6] == b"\x7fELF\x02\x01"
                     and int.from_bytes(header[18:20], "little") == machine)
        if not valid:
            raise SystemExit(f"{path.name} does not match {target} executable format.")


def quick_start(target: str, version: str) -> bytes:
    win = target.startswith("windows")
    prefix, suffix = (".\\", ".exe") if win else ("./", "")
    note = "Termux 请解压到 $HOME 下可执行的目录。\n" if target.startswith("termux") else ""
    # Include attribution from the frontend dependencies used to build the
    # embedded Web GUI. Never follow paths from the user's config directory.
    docs = CLIENT / "node_modules"
    third_party = [
        "@xterm/xterm/LICENSE", "@xterm/addon-fit/LICENSE", "svelte/LICENSE.md",
        "@novnc/novnc/LICENSE.txt", "@novnc/novnc/docs/LICENSE.MPL-2.0",
        "@novnc/novnc/vendor/pako/LICENSE",
    ]
    notices = "\n".join(name + "\n" + (docs / name).read_text(encoding="utf-8") for name in third_party)
    return f"""灵控 Web v{version} · {target} · Raintee

{note}1. 将四个程序放在同一目录，在该目录的本机终端运行 {prefix}lingkongd{suffix}。
2. 在本机浏览器打开终端给出的私密配对链接。不要转发链接或公开端口。
3. 在 Web 工作台添加并连接 SSH 目标，核对主机指纹。私钥仅保留在主控机。
4. 将 MCP 客户端的 stdio 程序设为 lingkong-mcp{suffix} 的绝对路径，并设置 LINGKONG_MODE=web。
5. 按需在工作台授权 AI 执行只读诊断，随时接管或交还。另开终端可检查服务状态。

   {prefix}lingkong-cli{suffix} web status

保持服务运行。结束使用时按 Ctrl+C 退出。升级时仅替换程序，保留原数据目录。
如本机已有仅监听 127.0.0.1:5900 且启用了认证的 VNC 服务，可以运行 {prefix}lingkongd{suffix} --vnc，手动打开本机桌面。
连接后默认仅查看。点击“允许键鼠”后可手动操作，按 Shift + Esc 返回仅查看。AI 无权查看和操作此画面。

Third-party notices
Unmodified noVNC 1.7.0 source: https://github.com/novnc/noVNC/tree/v1.7.0
{notices}
""".encode("utf-8")


def write_archive(path: Path, executables: list[Path], guide: bytes) -> None:
    # Never recurse into the build directory or inherit local paths, owners or permissions.
    if path.suffix == ".zip":
        with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as archive:
            for binary in executables:
                entry = zipfile.ZipInfo(binary.name)
                entry.create_system = 3
                entry.external_attr = (stat.S_IFREG | 0o755) << 16
                entry.compress_type = zipfile.ZIP_DEFLATED
                with binary.open("rb") as src, archive.open(entry, "w") as dst:
                    shutil.copyfileobj(src, dst)
            archive.writestr(zipfile.ZipInfo("QUICKSTART.txt"), guide)
        return
    with path.open("wb") as out, gzip.GzipFile(filename="", fileobj=out, mode="wb", mtime=0) as gz:
        with tarfile.open(mode="w|", fileobj=gz) as archive:
            for binary in executables:
                entry = tarfile.TarInfo(binary.name)
                entry.mode = 0o755
                entry.size = binary.stat().st_size
                with binary.open("rb") as src:
                    archive.addfile(entry, src)
            entry = tarfile.TarInfo("QUICKSTART.txt")
            entry.mode = 0o644
            entry.size = len(guide)
            archive.addfile(entry, io.BytesIO(guide))


def package(directory: Path, target: str) -> Path:
    version = json.loads((CLIENT / "package.json").read_text(encoding="utf-8"))["version"]
    if not re.fullmatch(r"\d+\.\d+\.\d+(?:-[a-zA-Z0-9.-]+)?", version):
        raise SystemExit("Invalid package version.")
    win = target.startswith("windows")
    names = [directory / (name + (".exe" if win else "")) for name in BINARIES]
    for binary in names:
        check_binary(binary, target)
    output = CLIENT / "target" / "portable" / f"v{version}"
    output.mkdir(parents=True, exist_ok=True)
    name = f"lingkong-web-v{version}-{target}" + (".zip" if win else ".tar.gz")
    with tempfile.TemporaryDirectory(dir=output) as temp:
        bundle = Path(temp) / name
        write_archive(bundle, names, quick_start(target, version))
        digest = hashlib.sha256()
        with bundle.open("rb") as f:
            while chunk := f.read(1024 * 1024):
                digest.update(chunk)
        checksum = Path(temp) / f"{name}.sha256"
        checksum.write_text(f"{digest.hexdigest()}  {name}\n", encoding="ascii", newline="\n")
        bundle.replace(output / name)
        checksum.replace(output / checksum.name)
    return output / name


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--package-only", action="store_true", help="Skip native builds.")
    parser.add_argument("--bin-dir", type=Path, help="Directory with four prebuilt executables.")
    parser.add_argument("--platform", choices=PLATFORMS, help="Package target (default: native).")
    args = parser.parse_args()
    if args.package_only != (args.bin_dir is not None):
        parser.error("Use --package-only and --bin-dir together.")
    target = args.platform or native_platform()
    if target not in PLATFORMS or (not args.package_only and target != native_platform()):
        parser.error("For cross-builds use --package-only --bin-dir DIR --platform TARGET.")
    print(package(args.bin_dir if args.package_only else build(), target))


if __name__ == "__main__":
    main()
