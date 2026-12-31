#!/usr/bin/env python3
"""
IdolFestive Python CI/CD Build & Packaging Swiss-Army Knife (stdlib-only).

Subcommands:
  doctor       Inspect host Rust, Android NDK, Termux packaging, and APK tools.
  bridge       Cross-compile Android ARM64 libIdolFestive.so, libUnpackIdolFestive.so, and libmain.so.
  billing-dex  Compile Android Private Exchange Material 3 overlay classes2.dex.
  android-server-jni  Cross-compile 16 KB aligned ARM64 libidolfestive_server_jni.so.
  android-server-apk  Build io.idolfestive.server Android APK (Linux, macOS, Windows).
  termux-bin   Cross-compile standalone ARM64 idolfestive binary for Termux.
  termux-deb   Build Termux aarch64 .deb package (pure stdlib ar/tar, no dpkg-deb required).
  termux-repo  Generate a GitHub Pages-ready Termux APT repo via termux-apt-repo.
  all          Run bridge + termux-deb (plus termux-repo when --with-repo is passed).
"""

from __future__ import annotations

import argparse
import gzip
import hashlib
import io
import os
import platform
import re
import shutil
import subprocess
import sys
import tarfile
from pathlib import Path
from typing import Iterable

REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_TARGET = "aarch64-linux-android"
DEFAULT_API_LEVEL = 24
TERMUX_PREFIX_REL = "data/data/com.termux/files/usr"
ALLOWED_ANDROID_BIONIC_LIBS = {
    "libc.so",
    "libdl.so",
    "libm.so",
    "liblog.so",
    "libandroid.so",
}


def run_cmd(
    cmd: list[str],
    *,
    env: dict[str, str] | None = None,
    cwd: Path | None = None,
    capture: bool = False,
) -> subprocess.CompletedProcess[str]:
    print(f"+ {' '.join(cmd)}", flush=True)
    return subprocess.run(
        cmd,
        cwd=str(cwd or REPO_ROOT),
        env=env,
        check=True,
        text=True,
        capture_output=capture,
    )


def detect_workspace_version() -> str:
    cargo_toml = (REPO_ROOT / "Cargo.toml").read_text(encoding="utf-8")
    m = re.search(
        r"(?ms)^\[workspace\.package\].*?^version\s*=\s*\"([^\"]+)\"", cargo_toml
    )
    return m.group(1) if m else "0.1.0"


def is_windows() -> bool:
    return platform.system().lower() == "windows"


def android_sdk_candidates() -> list[Path]:
    raw: list[str | None] = [
        os.environ.get("ANDROID_HOME"),
        os.environ.get("ANDROID_SDK_ROOT"),
    ]
    if is_windows():
        local_app_data = os.environ.get("LOCALAPPDATA")
        if local_app_data:
            raw.append(str(Path(local_app_data) / "Android/Sdk"))
    if platform.system().lower() == "darwin":
        raw.append(str(Path.home() / "Library/Android/sdk"))
    raw.extend(
        [
            str(Path.home() / ".local/android/sdk"),
            str(Path.home() / ".android-sdk"),
            str(Path.home() / "Android/Sdk"),
            "/opt/android-sdk",
        ]
    )
    out: list[Path] = []
    seen: set[str] = set()
    for item in raw:
        if not item:
            continue
        p = Path(item)
        key = str(p)
        if key not in seen:
            seen.add(key)
            out.append(p)
    return out


def find_android_sdk() -> Path | None:
    for cand in android_sdk_candidates():
        if (cand / "platforms").is_dir() or (cand / "build-tools").is_dir() or (cand / "ndk").is_dir():
            return cand.resolve()
    return None


def find_android_ndk(explicit: str | None = None) -> Path:
    candidates: list[Path] = []
    if explicit:
        candidates.append(Path(explicit))
    for var in (
        "ANDROID_NDK_HOME",
        "ANDROID_NDK_ROOT",
        "ANDROID_NDK_LATEST_HOME",
        "ANDROID_NDK",
    ):
        val = os.environ.get(var)
        if val:
            candidates.append(Path(val))
    if not is_windows():
        candidates.append(Path("/opt/android-ndk"))

    for sdk_root in android_sdk_candidates():
        ndk_parent = sdk_root / "ndk"
        if ndk_parent.is_dir():
            for child in sorted(ndk_parent.iterdir(), reverse=True):
                candidates.append(child)
        ndk_bundle = sdk_root / "ndk-bundle"
        if ndk_bundle.is_dir():
            candidates.append(ndk_bundle)

    for cand in candidates:
        if (cand / "toolchains/llvm/prebuilt").is_dir():
            return cand.resolve()

    raise SystemExit(
        "Error: Android NDK not found. Install android-ndk or set ANDROID_NDK_HOME / --ndk."
    )


def host_ndk_tag() -> str:
    sys_name = platform.system().lower()
    machine = platform.machine().lower()
    if machine in ("amd64", "x86_64"):
        machine = "x86_64"
    elif machine in ("arm64", "aarch64"):
        # Android NDK ships macOS host binaries under darwin-x86_64 (universal).
        machine = "x86_64" if sys_name == "darwin" else "aarch64"
    return f"{sys_name}-{machine}"


def resolve_tool_in_dir(bin_dir: Path, name: str) -> Path:
    suffixes = (".cmd", ".bat", ".exe", "") if is_windows() else ("",)
    for suffix in suffixes:
        cand = bin_dir / f"{name}{suffix}"
        if cand.is_file():
            return cand
    return bin_dir / (f"{name}.exe" if is_windows() else name)


def resolve_ndk_tools(ndk_dir: Path, target: str, api_level: int) -> dict[str, Path]:
    prebuilt = ndk_dir / "toolchains/llvm/prebuilt"
    tag_dir = prebuilt / host_ndk_tag()
    if not tag_dir.is_dir():
        subs = [p for p in prebuilt.iterdir() if p.is_dir()]
        if not subs:
            raise SystemExit(f"Error: No prebuilt LLVM toolchain found under {prebuilt}")
        tag_dir = subs[0]

    bin_dir = tag_dir / "bin"
    clang_prefix = "armv7a-linux-androideabi" if target == "armv7-linux-androideabi" else target
    cc = resolve_tool_in_dir(bin_dir, f"{clang_prefix}{api_level}-clang")
    cxx = resolve_tool_in_dir(bin_dir, f"{clang_prefix}{api_level}-clang++")
    ar = resolve_tool_in_dir(bin_dir, "llvm-ar")
    readelf = resolve_tool_in_dir(bin_dir, "llvm-readelf")
    nm = resolve_tool_in_dir(bin_dir, "llvm-nm")

    if not cc.is_file():
        raise SystemExit(f"Error: NDK clang wrapper not found at {cc}")

    return {
        "cc": cc,
        "cxx": cxx,
        "ar": ar,
        "readelf": readelf,
        "nm": nm,
    }


def make_android_cargo_env(ndk_dir: Path, target: str, api_level: int) -> tuple[dict[str, str], dict[str, Path]]:
    tools = resolve_ndk_tools(ndk_dir, target, api_level)
    env = os.environ.copy()
    target_env = target.replace("-", "_")
    target_upper = target_env.upper()

    env[f"CC_{target_env}"] = str(tools["cc"])
    env[f"CXX_{target_env}"] = str(tools["cxx"])
    env[f"AR_{target_env}"] = str(tools["ar"])
    env[f"CARGO_TARGET_{target_upper}_LINKER"] = str(tools["cc"])
    env[f"CARGO_TARGET_{target_upper}_AR"] = str(tools["ar"])
    return env, tools


def check_dynamic_exports(so_path: Path, required_symbols: Iterable[str], nm_tool: Path) -> list[str]:
    nm_cmd = [str(nm_tool), "-D", "--defined-only", str(so_path)] if nm_tool.is_file() else ["nm", "-D", "--defined-only", str(so_path)]
    proc = run_cmd(nm_cmd, capture=True)
    exported = proc.stdout
    found_lines: list[str] = []
    missing: list[str] = []
    for sym in required_symbols:
        matches = [line.strip() for line in exported.splitlines() if re.search(rf"\b{re.escape(sym)}\b", line)]
        if matches:
            found_lines.extend(matches)
        else:
            missing.append(sym)
    if missing:
        raise SystemExit(f"Error: {so_path.name} is missing required dynamic symbols: {missing}")
    return found_lines


def verify_elf_bionic_only(binary_path: Path, readelf_tool: Path) -> list[str]:
    tool = str(readelf_tool) if readelf_tool.is_file() else (shutil.which("readelf") or "readelf")
    proc = run_cmd([tool, "-d", str(binary_path)], capture=True)
    needed = re.findall(r"\(NEEDED\)\s+Shared library:\s+\[([^\]]+)\]", proc.stdout)
    unexpected = [lib for lib in needed if lib not in ALLOWED_ANDROID_BIONIC_LIBS]
    if unexpected:
        raise SystemExit(
            f"Error: {binary_path.name} links non-Bionic shared libraries {unexpected}; "
            f"Termux/Android portability requires only {sorted(ALLOWED_ANDROID_BIONIC_LIBS)}."
        )
    return needed


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def human_size(num_bytes: int) -> str:
    size = float(num_bytes)
    for unit in ("B", "KiB", "MiB", "GiB"):
        if size < 1024.0 or unit == "GiB":
            return f"{size:.2f} {unit}"
        size /= 1024.0
    return f"{num_bytes} B"


def build_tar_gz_bytes(entries: list[tuple[str, bytes, int]]) -> bytes:
    """Creates a deterministic root:root gzipped tar archive in memory."""
    buf = io.BytesIO()
    with gzip.GzipFile(filename="", mode="wb", fileobj=buf, mtime=0) as gz:
        with tarfile.open(fileobj=gz, mode="w", format=tarfile.GNU_FORMAT) as tf:
            created_dirs: set[str] = set()
            for rel_path, payload, mode in entries:
                clean = rel_path.lstrip("/")
                parts = clean.split("/")
                for i in range(1, len(parts)):
                    dpath = "./" + "/".join(parts[:i])
                    if dpath not in created_dirs:
                        di = tarfile.TarInfo(name=dpath)
                        di.type = tarfile.DIRTYPE
                        di.mode = 0o755
                        di.uid = 0
                        di.gid = 0
                        di.uname = "root"
                        di.gname = "root"
                        di.mtime = 0
                        tf.addfile(di)
                        created_dirs.add(dpath)

                info = tarfile.TarInfo(name="./" + clean)
                info.size = len(payload)
                info.mode = mode
                info.uid = 0
                info.gid = 0
                info.uname = "root"
                info.gname = "root"
                info.mtime = 0
                tf.addfile(info, io.BytesIO(payload))
    return buf.getvalue()


def write_ar_member(out: io.BufferedWriter, name: str, data: bytes) -> None:
    # Standard GNU/Debian ar member header (60 bytes ASCII).
    header = (
        f"{name:<16}"
        f"{0:<12}"
        f"{0:<6}"
        f"{0:<6}"
        f"{'100644':<8}"
        f"{len(data):<10}"
        "`\n"
    ).encode("ascii")
    assert len(header) == 60
    out.write(header)
    out.write(data)
    if len(data) % 2 == 1:
        out.write(b"\n")


def build_deb_archive(
    out_path: Path,
    *,
    package: str,
    version: str,
    arch: str,
    maintainer: str,
    homepage: str,
    description: str,
    recommends: str,
    files: list[tuple[str, Path, int]],
) -> Path:
    data_entries: list[tuple[str, bytes, int]] = []
    total_bytes = 0
    for dest_rel, src_path, mode in files:
        blob = src_path.read_bytes()
        total_bytes += len(blob)
        data_entries.append((dest_rel, blob, mode))

    installed_kb = max(1, (total_bytes + 1023) // 1024)
    control_text = (
        f"Package: {package}\n"
        f"Version: {version}\n"
        f"Architecture: {arch}\n"
        f"Maintainer: {maintainer}\n"
        f"Installed-Size: {installed_kb}\n"
        f"Recommends: {recommends}\n"
        f"Section: games\n"
        f"Priority: optional\n"
        f"Homepage: {homepage}\n"
        f"Description: {description}\n"
    ).encode("utf-8")

    control_tar_gz = build_tar_gz_bytes([("control", control_text, 0o644)])
    data_tar_gz = build_tar_gz_bytes(data_entries)
    debian_binary = b"2.0\n"

    out_path.parent.mkdir(parents=True, exist_ok=True)
    with out_path.open("wb") as f:
        f.write(b"!<arch>\n")
        write_ar_member(f, "debian-binary", debian_binary)
        write_ar_member(f, "control.tar.gz", control_tar_gz)
        write_ar_member(f, "data.tar.gz", data_tar_gz)

    return out_path


def cmd_doctor(args: argparse.Namespace) -> None:
    print(f"Repo root:       {REPO_ROOT}")
    print(f"Workspace ver:   {detect_workspace_version()}")
    print(f"Host platform:   {platform.system()} {platform.machine()} (NDK tag: {host_ndk_tag()})")
    sdk = find_android_sdk()
    print(f"Android SDK:     {sdk if sdk else 'MISSING'}")
    try:
        ndk = find_android_ndk(args.ndk)
        tools = resolve_ndk_tools(ndk, args.target, args.api_level)
        print(f"Android NDK:     {ndk}")
        print(f"NDK clang:       {tools['cc']}")
    except SystemExit as e:
        print(f"Android NDK:     MISSING ({e})")

    rust_targets = subprocess.run(
        ["rustup", "target", "list", "--installed"],
        text=True,
        capture_output=True,
    )
    installed = rust_targets.stdout.splitlines() if rust_targets.returncode == 0 else []
    print(f"Rust target OK:  {args.target in installed} ({args.target})")

    print(f"Tool {'javac':<15} {find_javac() or 'missing'}")
    print(f"Tool {'d8':<15} {find_d8() or 'missing'}")
    for tool in ("termux-apt-repo", "gpg", "zipalign", "apksigner", "keytool", "adb", "ar"):
        loc = shutil.which(tool)
        print(f"Tool {tool:<15} {loc or 'missing'}")


def cmd_bridge(args: argparse.Namespace) -> None:
    ndk = find_android_ndk(args.ndk)
    env, tools = make_android_cargo_env(ndk, args.target, args.api_level)
    target_upper = args.target.replace("-", "_").upper()
    existing_flags = env.get(f"CARGO_TARGET_{target_upper}_RUSTFLAGS", "")
    env[f"CARGO_TARGET_{target_upper}_RUSTFLAGS"] = (
        f"{existing_flags} -C link-arg=-Wl,-z,max-page-size=16384"
    ).strip()

    profile_args = ["--release"] if not args.debug else []
    profile_dir = "debug" if args.debug else "release"

    run_cmd(
        [
            "cargo",
            "build",
            *profile_args,
            "--target",
            args.target,
            "-p",
            "idolfestive-bridge",
            "-p",
            "idolfestive-unpack",
            "-p",
            "idolfestive-main-shim",
        ],
        env=env,
    )

    abi_dir = "arm64-v8a" if args.target == "aarch64-linux-android" else args.target
    out_dir = REPO_ROOT / "android" / abi_dir
    out_dir.mkdir(parents=True, exist_ok=True)

    target_dir = REPO_ROOT / "target" / args.target / profile_dir
    bridge_out = out_dir / "libIdolFestive.so"
    unpack_out = out_dir / "libUnpackIdolFestive.so"
    main_out = out_dir / "libmain.so"
    shutil.copy2(target_dir / "libIdolFestive.so", bridge_out)
    shutil.copy2(target_dir / "libUnpackIdolFestive.so", unpack_out)
    shutil.copy2(target_dir / "libmain.so", main_out)

    bridge_syms = check_dynamic_exports(
        bridge_out,
        ["JNI_OnLoad", "JNI_OnUnload", "idolfestive_bridge_start", "idolfestive_bridge_stop"],
        tools["nm"],
    )
    unpack_syms = check_dynamic_exports(
        unpack_out,
        ["Java_com_unity3d_player_UnityPlayer_unpackIdolFestive"],
        tools["nm"],
    )
    main_syms = check_dynamic_exports(
        main_out,
        ["JNI_OnLoad", "JNI_OnUnload"],
        tools["nm"],
    )
    bridge_libs = verify_elf_bionic_only(bridge_out, tools["readelf"])
    unpack_libs = verify_elf_bionic_only(unpack_out, tools["readelf"])
    main_libs = verify_elf_bionic_only(main_out, tools["readelf"])

    print("\nAndroid bridge + main shim build verified (16 KB aligned):")
    print(f"  {bridge_out} ({human_size(bridge_out.stat().st_size)})")
    print(f"    DT_NEEDED: {bridge_libs}")
    for line in bridge_syms:
        print(f"    export: {line}")
    print(f"  {unpack_out} ({human_size(unpack_out.stat().st_size)})")
    print(f"    DT_NEEDED: {unpack_libs}")
    for line in unpack_syms:
        print(f"    export: {line}")
    print(f"  {main_out} ({human_size(main_out.stat().st_size)})")
    print(f"    DT_NEEDED: {main_libs}")
    for line in main_syms:
        print(f"    export: {line}")


def find_javac() -> str | None:
    found = shutil.which("javac")
    if found:
        return found
    java_home = os.environ.get("JAVA_HOME")
    if java_home:
        cand = resolve_tool_in_dir(Path(java_home) / "bin", "javac")
        if cand.is_file():
            return str(cand)
    return None


def find_d8() -> str | None:
    for name in (("d8.bat", "d8.cmd", "d8") if is_windows() else ("d8",)):
        found = shutil.which(name)
        if found:
            return found
    for root in android_sdk_candidates():
        bt_dir = root / "build-tools"
        if not bt_dir.is_dir():
            continue
        for child in sorted(bt_dir.iterdir(), reverse=True):
            if not child.is_dir():
                continue
            cand = resolve_tool_in_dir(child, "d8")
            if cand.is_file():
                return str(cand.resolve())
    return None


def find_android_jar() -> Path:
    candidates: list[Path] = []
    for root in android_sdk_candidates():
        pdir = root / "platforms"
        if pdir.is_dir():
            for child in sorted(pdir.iterdir(), reverse=True):
                jar = child / "android.jar"
                if jar.is_file():
                    candidates.append(jar)
    if not candidates:
        raise SystemExit(
            "Error: android.jar not found in any Android SDK platforms/ directory."
        )
    return candidates[0].resolve()


def cmd_billing_dex(_args: argparse.Namespace) -> Path:
    import tempfile

    javac = find_javac()
    d8 = find_d8()
    if not javac or not d8:
        raise SystemExit(
            "Error: javac and Android SDK build-tools d8 must be installed (PATH, JAVA_HOME, or ANDROID_HOME/build-tools) to build classes2.dex."
        )
    android_jar = find_android_jar()
    overlay_root = REPO_ROOT / "android/billing-overlay"
    src_dir = overlay_root / "src"
    stubs_dir = overlay_root / "stubs"
    out_dex = overlay_root / "classes2.dex"

    java_files = sorted(src_dir.rglob("*.java"))
    stub_files = sorted(stubs_dir.rglob("*.java"))
    if not java_files:
        raise SystemExit(f"Error: no Java sources found under {src_dir}")

    with tempfile.TemporaryDirectory(prefix="idolfestive_billing_dex_") as td:
        td_path = Path(td)
        classes_dir = td_path / "classes"
        dex_out_dir = td_path / "dex"
        classes_dir.mkdir(parents=True, exist_ok=True)
        dex_out_dir.mkdir(parents=True, exist_ok=True)

        run_cmd(
            [
                javac,
                "--release",
                "8",
                "-classpath",
                str(android_jar),
                "-d",
                str(classes_dir),
                *[str(p) for p in stub_files],
                *[str(p) for p in java_files],
            ]
        )

        # Exclude compile-time stubs (BillingListener, UnityPlayer) so classes.dex stays authoritative.
        stub_rel_classes = {
            "com/klab/jackpot/billing/BillingListener.class",
            "com/unity3d/player/UnityPlayer.class",
        }
        class_files = sorted(
            p
            for p in classes_dir.rglob("*.class")
            if p.relative_to(classes_dir).as_posix() not in stub_rel_classes
        )
        if not class_files:
            raise SystemExit("Error: no compiled class files to package into classes2.dex")
        forbidden_inner = [
            p.relative_to(classes_dir).as_posix()
            for p in class_files
            if p.relative_to(classes_dir).as_posix().startswith("com/klab/jackpot/billing/UnityBridge$")
        ]
        if forbidden_inner:
            raise SystemExit(
                f"Error: UnityBridge must not declare inner/lambda classes (shadowed by classes.dex): {forbidden_inner}"
            )

        run_cmd(
            [
                d8,
                "--release",
                "--min-api",
                "21",
                "--lib",
                str(android_jar),
                "--output",
                str(dex_out_dir),
                *[str(p) for p in class_files],
            ]
        )

        built_dex = dex_out_dir / "classes.dex"
        if not built_dex.is_file():
            raise SystemExit(f"Error: d8 did not produce {built_dex}")
        shutil.copy2(built_dex, out_dex)

    print("\nAndroid Private Exchange overlay DEX verified:")
    print(f"  Path:    {out_dex}")
    print(f"  Size:    {human_size(out_dex.stat().st_size)}")
    print(f"  SDK jar: {android_jar}")
    print(f"  SHA-256: {sha256_file(out_dex)}")
    return out_dex


def cmd_termux_bin(args: argparse.Namespace) -> Path:
    ndk = find_android_ndk(args.ndk)
    env, tools = make_android_cargo_env(ndk, args.target, args.api_level)
    profile_args = ["--release"] if not args.debug else []
    profile_dir = "debug" if args.debug else "release"

    run_cmd(
        [
            "cargo",
            "build",
            *profile_args,
            "--target",
            args.target,
            "-p",
            "idolfestive-server",
            "--bin",
            "idolfestive",
        ],
        env=env,
    )

    built_bin = REPO_ROOT / "target" / args.target / profile_dir / "idolfestive"
    out_dir = REPO_ROOT / "dist/termux/bin"
    out_dir.mkdir(parents=True, exist_ok=True)
    out_bin = out_dir / "idolfestive"
    shutil.copy2(built_bin, out_bin)
    out_bin.chmod(0o755)

    needed = verify_elf_bionic_only(out_bin, tools["readelf"])
    print("\nTermux idolfestive binary verified:")
    print(f"  Path:      {out_bin}")
    print(f"  Size:      {human_size(out_bin.stat().st_size)}")
    print(f"  DT_NEEDED: {needed} (100% Android Bionic + bundled SQLite + rustls)")
    print(f"  SHA-256:   {sha256_file(out_bin)}")
    return out_bin


def cmd_termux_deb(args: argparse.Namespace) -> Path:
    bin_path = REPO_ROOT / "dist/termux/bin/idolfestive"
    if not args.skip_build or not bin_path.is_file():
        bin_path = cmd_termux_bin(args)

    launcher = REPO_ROOT / "scripts/termux-idolfestive.sh"
    if not launcher.is_file():
        raise SystemExit(f"Error: Termux launcher script missing at {launcher}")

    version = args.version or detect_workspace_version()
    deb_arch = "aarch64" if args.target == "aarch64-linux-android" else args.target
    deb_path = REPO_ROOT / "dist/termux/debs" / f"idolfestive_{version}_{deb_arch}.deb"

    build_deb_archive(
        deb_path,
        package="idolfestive",
        version=version,
        arch=deb_arch,
        maintainer=args.maintainer,
        homepage=args.homepage,
        recommends="termux-api",
        description=(
            "IdolFestive SIFAS private server for Termux\n"
            " Includes the standalone idolfestive binary (bundled SQLite + rustls)\n"
            " and the idolfestive-termux wake-lock / Termux:API notification helper."
        ),
        files=[
            (f"{TERMUX_PREFIX_REL}/bin/idolfestive", bin_path, 0o755),
            (f"{TERMUX_PREFIX_REL}/bin/idolfestive-termux", launcher, 0o755),
        ],
    )

    print("\nTermux .deb package created:")
    print(f"  Path:    {deb_path}")
    print(f"  Size:    {human_size(deb_path.stat().st_size)}")
    print(f"  SHA-256: {sha256_file(deb_path)}")
    if shutil.which("ar"):
        proc = run_cmd(["ar", "t", str(deb_path)], capture=True)
        print(f"  Members: {', '.join(proc.stdout.split())}")
    return deb_path


def cmd_termux_repo(args: argparse.Namespace) -> None:
    tool = shutil.which("termux-apt-repo")
    if not tool:
        raise SystemExit(
            "Error: termux-apt-repo not found in PATH. Install with:\n"
            "  pip3 install termux-apt-repo   (Linux/CI)\n"
            "  pkg install termux-apt-repo    (Termux)"
        )

    debs_dir = Path(args.input_dir).resolve()
    out_dir = Path(args.output_dir).resolve()
    if not debs_dir.is_dir() or not list(debs_dir.glob("*.deb")):
        raise SystemExit(f"Error: No .deb files found in {debs_dir}. Run 'termux-deb' first.")

    cmd = [tool]
    if args.sign:
        cmd.append("--sign")
    cmd.extend([str(debs_dir), str(out_dir), args.dist, args.comp])
    run_cmd(cmd)

    if args.gpg_key:
        gpg = shutil.which("gpg")
        if not gpg:
            raise SystemExit("Error: --gpg-key specified but gpg is not installed.")
        key_out = out_dir / "idolfestive.gpg"
        proc = subprocess.run(
            [gpg, "--export", args.gpg_key],
            check=True,
            capture_output=True,
        )
        key_out.write_bytes(proc.stdout)
        print(f"Exported public GPG key to {key_out}")

    print(f"\nGitHub Pages APT repository ready at: {out_dir}")


def cmd_android_server_jni(args: argparse.Namespace) -> Path:
    ndk_dir = find_android_ndk(args.ndk)
    api_level = max(args.api_level, 26)
    env, tools = make_android_cargo_env(ndk_dir, args.target, api_level)
    target_upper = args.target.replace("-", "_").upper()
    existing_flags = env.get(f"CARGO_TARGET_{target_upper}_RUSTFLAGS", "")
    env[f"CARGO_TARGET_{target_upper}_RUSTFLAGS"] = (
        f"{existing_flags} -C link-arg=-Wl,-z,max-page-size=16384"
    ).strip()

    profile_dir = "debug" if args.debug else "release"
    cmd = ["cargo", "build", "--target", args.target, "-p", "idolfestive-android-jni"]
    if not args.debug:
        cmd.append("--release")
    run_cmd(cmd, env=env)

    built_so = REPO_ROOT / "target" / args.target / profile_dir / "libidolfestive_server_jni.so"
    if not built_so.is_file():
        raise SystemExit(f"Error: expected native library not found at {built_so}")

    verify_elf_bionic_only(built_so, tools["readelf"])
    check_dynamic_exports(
        built_so,
        [
            "Java_io_idolfestive_server_NativeBridge_startServer",
            "Java_io_idolfestive_server_NativeBridge_stopServer",
            "Java_io_idolfestive_server_NativeBridge_probeExternalServer",
            "Java_io_idolfestive_server_NativeBridge_startImportReceiver",
            "Java_io_idolfestive_server_NativeBridge_createUserBackup",
            "Java_io_idolfestive_server_NativeBridge_patchApkUnsignedAligned",
        ],
        tools["nm"],
    )

    abi_dir = "arm64-v8a" if args.target == "aarch64-linux-android" else args.target
    dst_dir = REPO_ROOT / "android/server-app/app/src/main/jniLibs" / abi_dir
    dst_dir.mkdir(parents=True, exist_ok=True)
    dst_so = dst_dir / "libidolfestive_server_jni.so"
    shutil.copy2(built_so, dst_so)
    print(f"\nCopied 16 KB aligned JNI library to {dst_so} ({human_size(dst_so.stat().st_size)})")
    return dst_so


def stage_android_server_payloads(*, require_payloads: bool = False) -> int:
    """Copies prebuilt ARM64 bridge .so files, billing overlay DEX, and stock delta JSONs
    into android/server-app/app/src/main/assets/payloads/ for 100% offline on-device patching."""
    payload_root = REPO_ROOT / "android/server-app/app/src/main/assets/payloads"
    copies: list[tuple[Path, Path, str]] = [
        (
            REPO_ROOT / "android/arm64-v8a/libIdolFestive.so",
            payload_root / "arm64-v8a/libIdolFestive.so",
            "python3 scripts/idolfestive_build.py bridge",
        ),
        (
            REPO_ROOT / "android/arm64-v8a/libUnpackIdolFestive.so",
            payload_root / "arm64-v8a/libUnpackIdolFestive.so",
            "python3 scripts/idolfestive_build.py bridge",
        ),
        (
            REPO_ROOT / "android/arm64-v8a/libmain.so",
            payload_root / "arm64-v8a/libmain.so",
            "python3 scripts/idolfestive_build.py bridge",
        ),
        (
            REPO_ROOT / "android/billing-overlay/classes2.dex",
            payload_root / "billing-overlay/classes2.dex",
            "python3 scripts/idolfestive_build.py billing-dex",
        ),
    ]
    deltas_dir = REPO_ROOT / "android/stock_patches"
    delta_files = sorted(deltas_dir.glob("*.delta.json")) if deltas_dir.is_dir() else []
    for delta in delta_files:
        copies.append((delta, payload_root / "stock_patches" / delta.name, "git checkout android/stock_patches"))

    staged = 0
    missing: list[tuple[Path, str]] = []
    for src, dst, hint in copies:
        if src.is_file():
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dst)
            staged += 1
        else:
            missing.append((src, hint))

    if not delta_files:
        missing.append((deltas_dir / "*.delta.json", "check android/stock_patches/"))

    print(f"Staged {staged} offline patching payload files into {payload_root}")
    if missing:
        lines = [
            f"  - {src.relative_to(REPO_ROOT) if src.is_relative_to(REPO_ROOT) else src} (build with: {hint})"
            for src, hint in missing
        ]
        msg = (
            "WARNING: Missing offline APK patching payloads; on-device patching will be incomplete:\n"
            + "\n".join(lines)
        )
        if require_payloads:
            raise SystemExit(f"Error: {msg}")
        print(msg, file=sys.stderr)
    return staged


def cmd_android_server_apk(args: argparse.Namespace) -> Path:
    if getattr(args, "with_payloads", False):
        cmd_bridge(args)
        cmd_billing_dex(args)

    if not getattr(args, "skip_jni", False):
        cmd_android_server_jni(args)

    stage_android_server_payloads(require_payloads=getattr(args, "require_payloads", False))
    app_dir = REPO_ROOT / "android/server-app"
    gradlew = app_dir / ("gradlew.bat" if is_windows() else "gradlew")
    if not gradlew.is_file():
        raise SystemExit(f"Error: Gradle wrapper not found at {gradlew}")

    local_props = app_dir / "local.properties"
    chosen_sdk = find_android_sdk()
    if not local_props.is_file() and chosen_sdk is not None:
        # Java Properties treats forward slashes cleanly on both Windows and Unix.
        local_props.write_text(f"sdk.dir={chosen_sdk.as_posix()}\n", encoding="utf-8")

    gradle_task = "assembleRelease" if getattr(args, "release_apk", False) else "assembleDebug"
    env = os.environ.copy()
    if chosen_sdk is not None and not env.get("ANDROID_HOME"):
        env["ANDROID_HOME"] = str(chosen_sdk)
        env["ANDROID_SDK_ROOT"] = str(chosen_sdk)

    gradle_cmd = ["cmd", "/c", str(gradlew), gradle_task] if is_windows() else [str(gradlew), gradle_task]
    run_cmd(gradle_cmd, cwd=app_dir, env=env)

    out_sub = "release" if getattr(args, "release_apk", False) else "debug"
    apk_glob = list((app_dir / "app/build/outputs/apk" / out_sub).glob("*.apk"))
    if not apk_glob:
        raise SystemExit(f"Error: Gradle succeeded but no APK found under app/build/outputs/apk/{out_sub}")
    built_apk = apk_glob[0]
    dist_dir = REPO_ROOT / "dist/android"
    dist_dir.mkdir(parents=True, exist_ok=True)
    dst_apk = dist_dir / f"idolfestive-server-{out_sub}.apk"
    shutil.copy2(built_apk, dst_apk)
    print("\nAndroid Server APK built:")
    print(f"  Path:    {dst_apk}")
    print(f"  Size:    {human_size(dst_apk.stat().st_size)}")
    print(f"  SHA-256: {sha256_file(dst_apk)}")
    return dst_apk


def find_appimagetool(explicit: str | None = None) -> Path | None:
    if explicit:
        p = Path(explicit)
        if p.is_file():
            return p.resolve()
    env_tool = os.environ.get("APPIMAGETOOL")
    if env_tool and Path(env_tool).is_file():
        return Path(env_tool).resolve()
    for name in ("appimagetool", "appimagetool-x86_64.AppImage", "appimagetool-aarch64.AppImage"):
        found = shutil.which(name)
        if found:
            return Path(found).resolve()
    return None


def copy_ldd_library(binary: Path, lib_prefix: str, dest_dir: Path) -> bool:
    ldd = shutil.which("ldd")
    if not ldd:
        return False
    proc = subprocess.run([ldd, str(binary)], text=True, capture_output=True)
    if proc.returncode != 0:
        return False
    for line in proc.stdout.splitlines():
        if lib_prefix in line and "=>" in line:
            parts = line.split("=>", 1)[1].strip().split()
            if parts and parts[0].startswith("/"):
                src = Path(parts[0])
                if src.is_file():
                    dest_dir.mkdir(parents=True, exist_ok=True)
                    soname = line.split("=>", 1)[0].strip()
                    shutil.copy2(src.resolve(), dest_dir / soname)
                    return True
    return False


def cmd_appimage(args: argparse.Namespace) -> Path:
    if platform.system().lower() != "linux":
        raise SystemExit("Error: Linux AppImage packaging must be run on Linux.")

    profile_dir = "debug" if args.debug else "release"
    if not getattr(args, "skip_build", False):
        cmd = ["cargo", "build", "-p", "idolfestive-server", "-p", "idolfestive-gui"]
        if not args.debug:
            cmd.insert(2, "--release")
        run_cmd(cmd)

    gui_bin = REPO_ROOT / "target" / profile_dir / "idolfestive-gui"
    srv_bin = REPO_ROOT / "target" / profile_dir / "idolfestive"
    for bin_path in (gui_bin, srv_bin):
        if not bin_path.is_file():
            raise SystemExit(f"Error: expected binary missing at {bin_path}; run without --skip-build first.")

    desktop_src = REPO_ROOT / "packaging/linux/io.idolfestive.gui.desktop"
    metainfo_src = REPO_ROOT / "packaging/linux/io.idolfestive.gui.metainfo.xml"
    icon_256 = REPO_ROOT / "packaging/icons/idolfestive-256.png"
    icon_512 = REPO_ROOT / "packaging/icons/idolfestive-512.png"
    for req in (desktop_src, metainfo_src, icon_256, icon_512):
        if not req.is_file():
            raise SystemExit(f"Error: required packaging file missing at {req}")

    dist_dir = REPO_ROOT / "dist/linux"
    appdir = dist_dir / "IdolFestive.AppDir"
    if appdir.exists():
        shutil.rmtree(appdir)

    usr_bin = appdir / "usr/bin"
    usr_lib = appdir / "usr/lib"
    usr_apps = appdir / "usr/share/applications"
    usr_meta = appdir / "usr/share/metainfo"
    icon_dir_256 = appdir / "usr/share/icons/hicolor/256x256/apps"
    icon_dir_512 = appdir / "usr/share/icons/hicolor/512x512/apps"
    for d in (usr_bin, usr_lib, usr_apps, usr_meta, icon_dir_256, icon_dir_512):
        d.mkdir(parents=True, exist_ok=True)

    shutil.copy2(gui_bin, usr_bin / "idolfestive-gui")
    shutil.copy2(srv_bin, usr_bin / "idolfestive")
    (usr_bin / "idolfestive-gui").chmod(0o755)
    (usr_bin / "idolfestive").chmod(0o755)

    # Bundle libsqlite3 so the AppImage runs across distros without a system SQLite package.
    copy_ldd_library(gui_bin, "libsqlite3.so", usr_lib)

    shutil.copy2(desktop_src, appdir / "io.idolfestive.gui.desktop")
    shutil.copy2(desktop_src, usr_apps / "io.idolfestive.gui.desktop")
    shutil.copy2(metainfo_src, usr_meta / "io.idolfestive.gui.metainfo.xml")
    shutil.copy2(icon_256, appdir / "io.idolfestive.gui.png")
    shutil.copy2(icon_256, appdir / ".DirIcon")
    shutil.copy2(icon_256, icon_dir_256 / "io.idolfestive.gui.png")
    shutil.copy2(icon_512, icon_dir_512 / "io.idolfestive.gui.png")

    apprun = appdir / "AppRun"
    apprun.write_text(
        "#!/usr/bin/env sh\n"
        "set -eu\n"
        'HERE="$(dirname "$(readlink -f "$0")")"\n'
        'export PATH="$HERE/usr/bin:${PATH:-}"\n'
        'export LD_LIBRARY_PATH="$HERE/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"\n'
        'if [ "${1:-}" = "--server" ]; then\n'
        "  shift\n"
        '  exec "$HERE/usr/bin/idolfestive" "$@"\n'
        "fi\n"
        'exec "$HERE/usr/bin/idolfestive-gui" "$@"\n',
        encoding="utf-8",
    )
    apprun.chmod(0o755)

    version = args.version or detect_workspace_version()
    machine = platform.machine().lower()
    arch = "x86_64" if machine in ("amd64", "x86_64") else machine
    out_path = (
        Path(args.output).resolve()
        if getattr(args, "output", None)
        else (dist_dir / f"IdolFestive-{version}-{arch}.AppImage")
    )

    tool = find_appimagetool(getattr(args, "appimagetool", None))
    if not tool:
        print(f"\nStaged Linux AppDir at: {appdir}")
        raise SystemExit(
            "Error: appimagetool not found (checked --appimagetool, APPIMAGETOOL, and PATH).\n"
            f"Install appimagetool and run:\n"
            f"  ARCH={arch} APPIMAGE_EXTRACT_AND_RUN=1 appimagetool {appdir} {out_path}"
        )

    env = os.environ.copy()
    env["ARCH"] = arch
    env["APPIMAGE_EXTRACT_AND_RUN"] = "1"
    run_cmd([str(tool), str(appdir), str(out_path)], env=env)
    out_path.chmod(0o755)

    print("\nLinux AppImage built:")
    print(f"  Path:    {out_path}")
    print(f"  Size:    {human_size(out_path.stat().st_size)}")
    print(f"  SHA-256: {sha256_file(out_path)}")
    return out_path


def cmd_all(args: argparse.Namespace) -> None:
    cmd_bridge(args)
    cmd_termux_deb(args)
    if args.with_repo:
        cmd_termux_repo(args)


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        description="IdolFestive Python CI/CD build and Android/Termux packaging tool"
    )
    p.add_argument("--ndk", help="Explicit Android NDK directory (auto-detected if omitted)")
    p.add_argument("--target", default=DEFAULT_TARGET, help=f"Rust Android target (default: {DEFAULT_TARGET})")
    p.add_argument("--api-level", type=int, default=DEFAULT_API_LEVEL, help=f"Android API level (default: {DEFAULT_API_LEVEL})")
    p.add_argument("--debug", action="store_true", help="Build debug profile instead of release")

    sub = p.add_subparsers(dest="command", required=True)

    sub.add_parser("doctor", help="Check host Rust, Android NDK, and packaging tools")
    sub.add_parser("bridge", help="Cross-compile 16 KB aligned ARM64 libIdolFestive.so, libUnpackIdolFestive.so, and libmain.so")
    sub.add_parser("billing-dex", help="Compile Android Private Exchange Material 3 overlay classes2.dex")
    sub.add_parser("android-server-jni", help="Cross-compile 16 KB aligned ARM64 libidolfestive_server_jni.so")
    p_srv_apk = sub.add_parser("android-server-apk", help="Build io.idolfestive.server Android APK")
    p_srv_apk.add_argument("--skip-jni", action="store_true", help="Reuse existing jniLibs/arm64-v8a/libidolfestive_server_jni.so")
    p_srv_apk.add_argument("--with-payloads", action="store_true", help="Build bridge .so files and billing-dex before packaging the APK")
    p_srv_apk.add_argument("--require-payloads", action="store_true", help="Fail if any offline patching payload (.so, classes2.dex, delta.json) is missing")
    p_srv_apk.add_argument("--release-apk", action="store_true", help="Run Gradle assembleRelease instead of assembleDebug")
    sub.add_parser("termux-bin", help="Cross-compile ARM64 idolfestive binary for Termux")

    p_deb = sub.add_parser("termux-deb", help="Build Termux aarch64 .deb package")
    p_deb.add_argument("--skip-build", action="store_true", help="Package existing dist/termux/bin/idolfestive without rebuilding")
    p_deb.add_argument("--version", help="Override .deb package version (default: workspace Cargo.toml version)")
    p_deb.add_argument("--maintainer", default="IdolFestive Maintainers <noreply@localhost>")
    p_deb.add_argument("--homepage", default="https://github.com/Mizumo-prjkt/idolfestive")

    p_repo = sub.add_parser("termux-repo", help="Generate APT repo via termux-apt-repo")
    p_repo.add_argument("--input-dir", default=str(REPO_ROOT / "dist/termux/debs"))
    p_repo.add_argument("--output-dir", default=str(REPO_ROOT / "dist/termux/repo"))
    p_repo.add_argument("--dist", default="stable")
    p_repo.add_argument("--comp", default="main")
    p_repo.add_argument("--sign", action="store_true", help="Sign APT metadata with GPG (recommended)")
    p_repo.add_argument("--gpg-key", help="Export public GPG key ID/email to <output-dir>/idolfestive.gpg")

    p_appimg = sub.add_parser("appimage", help="Build Linux AppImage bundling idolfestive-gui and idolfestive")
    p_appimg.add_argument("--skip-build", action="store_true", help="Reuse already-compiled target binaries")
    p_appimg.add_argument("--version", help="Override AppImage filename version (default: workspace Cargo.toml version)")
    p_appimg.add_argument("--appimagetool", help="Explicit path to appimagetool binary or AppImage")
    p_appimg.add_argument("--output", help="Explicit output .AppImage file path")

    p_all = sub.add_parser("all", help="Build Android bridge .so libraries and Termux .deb package")
    p_all.add_argument("--skip-build", action="store_true", help=argparse.SUPPRESS)
    p_all.add_argument("--version", help="Override .deb package version")
    p_all.add_argument("--maintainer", default="IdolFestive Maintainers <noreply@localhost>")
    p_all.add_argument("--homepage", default="https://github.com/Mizumo-prjkt/idolfestive")
    p_all.add_argument("--with-repo", action="store_true", help="Also generate APT repo via termux-apt-repo")
    p_all.add_argument("--input-dir", default=str(REPO_ROOT / "dist/termux/debs"))
    p_all.add_argument("--output-dir", default=str(REPO_ROOT / "dist/termux/repo"))
    p_all.add_argument("--dist", default="stable")
    p_all.add_argument("--comp", default="main")
    p_all.add_argument("--sign", action="store_true")
    p_all.add_argument("--gpg-key")

    return p


def main() -> None:
    parser = build_parser()
    args = parser.parse_args()
    dispatch = {
        "doctor": cmd_doctor,
        "bridge": cmd_bridge,
        "billing-dex": cmd_billing_dex,
        "android-server-jni": cmd_android_server_jni,
        "android-server-apk": cmd_android_server_apk,
        "termux-bin": cmd_termux_bin,
        "termux-deb": cmd_termux_deb,
        "termux-repo": cmd_termux_repo,
        "appimage": cmd_appimage,
        "all": cmd_all,
    }
    dispatch[args.command](args)


if __name__ == "__main__":
    main()
