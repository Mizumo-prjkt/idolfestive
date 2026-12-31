<p align="center">
  <img src="packaging/icons/idolfestive-256.png" width="128" height="128" alt="IdolFestive app icon" />
</p>

<h1 align="center">IdolFestive</h1>

<p align="center">
  Private server, native desktop control panel, and Android companion suite for Love Live! School Idol Festival ALL STARS (SIFAS).
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-PolyForm%20Noncommercial%201.0.0-blue.svg" alt="PolyForm Noncommercial License 1.0.0" /></a>
  <a href="https://github.com/Mizumo-prjkt/idolfestive/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/Mizumo-prjkt/idolfestive/ci.yml?branch=main" alt="CI Build &amp; Test" /></a>
</p>

> **Strict Non-Monetization Notice:** This project must not be monetized in any way possible. Do not charge for access, sell accounts or in-game currency, gate features behind donations or paywalls, run paid hosting, or redistribute copyrighted game assets or APKs. IdolFestive was built as an attempt to rework how a Love Live! School Idol Festival ALL STARS (SIFAS) private server should run: lean on resources, offline-capable, transparent about where data lives, and controllable without embedding a web panel inside a phone app.

## About

IdolFestive bundles a standalone Rust server (`idolfestive`), a native GPUI desktop control panel (`idolfestive-gui`), a Linux AppImage distribution, an Android companion app (`io.idolfestive.server`), modular Rust Android bridge libraries (`libIdolFestive.so`, `libUnpackIdolFestive.so`, `libmain.so`), and Termux packaging tools.

## Preview

<p align="center">
  <img src="docs/images/desktop-overview.png" alt="IdolFestive desktop control panel Overview in dark mode" width="100%" />
</p>

| Light Mode | First-Time Setup Wizard |
|---|---|
| ![IdolFestive desktop Overview in light mode](docs/images/desktop-overview-light.png) | ![IdolFestive 9-step Setup Wizard](docs/images/desktop-setup.png) |

<!-- _Android companion app (`io.idolfestive.server`) screenshots can be added once captured on a device or emulator._ -->

## Required External Data Sources

No copyrighted game files, masterdata databases, or APKs are bundled in this repository. Before running the server, fetch the required external archives yourself:

- **Assets (CDN metapacks and `.tar` archives):** https://archive.org/download/ll-sifas-cdn-data
- **Database (masterdata DBs, `dictionary.json`, `stages/`, `event/`, and `daily_theater/`):** https://github.com/arina999999997/harasho/tree/master/db or https://archive.org/details/harasho-master
- **Server init JSONs (optional):** Built-in clean-room Rust defaults generate Tutorial Scouting, permanent All-Stars / school / UR-guaranteed scouting banners, and Gold + Radiance Exchange Shop entries directly from your loaded `masterdata.db`. If you prefer pre-built SIFAS init JSONs (`gacha.json`, `trade.json`, `wordlist_gl.json`, `wordlist_jp.json`), fetch them from https://archive.org/details/sifas_init_server_json and point `paths.server_init_jsons_dir` to that folder. See [MANUAL.md](MANUAL.md#optional-server-init-jsons-overrides).
- **Game client APK (bring your own):** Obtain a clean stock SIFAS GL 3.12.0 APK from APKPure (no direct download link is provided here) and patch it with the built-in APK Patcher. The repo includes the clean-room stock delta manifest at [`android/stock_patches/gl_3.12.0.delta.json`](android/stock_patches/gl_3.12.0.delta.json) with zero copyrighted binaries.

Keep downloaded folders anywhere on disk and select them during the Setup Wizard or under **Settings -> Data Paths** in `idolfestive-gui` (or directly in `config.json`). See [MANUAL.md](MANUAL.md) for the exact folder layout.

## Features

- **Private server (`idolfestive`):** Signed KLab RPC protocol (`HMAC-SHA1`, RSA OAEP-SHA1/PKCS1v15/PSS, `HwdKeyset` stream cipher), flat-array `KlabDict` wire format, Global (`en`/`ko`/`zh`) and Japan (`ja`) regions, Story and Exchange events with live leaderboards, Limited Scouting, Daily Theater (official and custom), Login Bonus and Birthday campaigns, and All Stars Pass modes (`free_auto` or `in_game_exchange`).
- **Desktop control panel (`idolfestive-gui`):** 9-step Setup Wizard, one-click phone pairing (**Connect Phone**), explicit **Data Paths** with inline RSA key generation, offline readiness checks, HTTP traffic inspector, ADB USB reverse management, accounts and moderation, notice and live event editors, WAL-safe backups, local crash telemetry viewer, and built-in SIFAS APK patcher.
- **Android companion app (`io.idolfestive.server`):** Material 3 Expressive Android app with no embedded web dashboard:
  - **Standalone Mode:** Hosts the server inside Android internal app storage (`/data/data/...`) with SAF asset importing for Core, Global, and Japan data, local `.tar` or custom CDN URL delivery, and on-device stock APK patching.
  - **Client Mode:** Controls a desktop or Linux `idolfestive` server over encrypted Noise (`Noise_IKpsk2`) Control RPC with Wireless LAN Handshake Pairing and 6-digit SAS verification.
- **Web Admin and player portal:** Included on desktop/server hosts only (excluded from the Android APK), secured with Argon2id password hashing and self-hosted ALTCHA SHA-256 Proof-of-Work.
- **Offline `.tar` CDN streaming:** Serves 20+ GB SIFAS asset archives directly from uncompressed `sifas-*-cdn-assets-*.tar` files via header offset indexing without extracting files to disk.
- **Android 15/16 (16 KB page size) bridge:** Modular Rust libraries (`libIdolFestive.so`, `libUnpackIdolFestive.so`, `libmain.so` trampoline) and a clean-room Private Exchange billing DEX overlay (`com.idolfestive.billing`).

## Installation & Quick Start

### Requirements

- **Desktop:** Rust toolchain (Edition 2024 / Cargo). On Linux, development headers for XCB, XKB, Vulkan/Wayland, Fontconfig, and SQLite (`libsqlite3-dev`).
- **Android builds (optional):** `rustup target add aarch64-linux-android`, Android NDK, Android SDK (API 35 + build-tools), and JDK 17.

### Linux AppImage

Download the prebuilt `IdolFestive-*-x86_64.AppImage` from GitHub Actions artifacts, or build it locally (requires `appimagetool` in `PATH` or `--appimagetool`):

```bash
python3 scripts/idolfestive_build.py appimage
chmod +x dist/linux/IdolFestive-*-x86_64.AppImage

# Launch desktop control panel (bundles idolfestive server binary inside)
./dist/linux/IdolFestive-0.1.0-x86_64.AppImage

# Or invoke the bundled CLI server directly
./dist/linux/IdolFestive-0.1.0-x86_64.AppImage --server --check --json-report
```

### Build Desktop Binaries from Source

```bash
cargo build --release -p idolfestive-server -p idolfestive-gui
```

Outputs are written to `target/release/idolfestive` and `target/release/idolfestive-gui` (with `.exe` on Windows).

### Launch & Configure

```bash
./target/release/idolfestive-gui --workspace-root .
```

On first launch, the Setup Wizard guides you through legal acknowledgments, explicit data directories, RSA keypair generation, network binding, optional APK patching, and Light/Dark theme selection.

### Server CLI Flow

```bash
# Generate your own RSA keypair (honors paths.keys_dir in config.json or workspace root)
./target/release/idolfestive --generate-keys

# Verify config, databases, masterdata, and local CDN without binding a port
./target/release/idolfestive --check --json-report

# Start in the foreground or as a detached daemon
./target/release/idolfestive --region-mode en
./target/release/idolfestive --daemon
```

### Build Android Artifacts

```bash
python3 scripts/idolfestive_build.py doctor
python3 scripts/idolfestive_build.py android-server-apk --with-payloads --require-payloads
```

## Workspace Layout

| Path | Role |
|---|---|
| [`crates/idolfestive-core`](crates/idolfestive-core) | Runtime config, explicit path resolver (`ResolvedPaths`), KLab crypto, `KlabDict` wire types, Argon2id/ALTCHA auth, Noise Control RPC & LAN pairing, daemon IPC, ADB helpers, HTTP log, and Linux sysmon. |
| [`crates/idolfestive-clientdb`](crates/idolfestive-clientdb) | Binary `masterdata_*` manifest codec, chunked client DB verifier/rekeyer, `asset_{a,i}_{lang}.db` indexer, `.tar` `LocalCdnStore`, and streaming SIFAS APK inspector/patcher. |
| [`crates/idolfestive-gamedata`](crates/idolfestive-gamedata) | Region-shared `SharedMasterdata`, lazy SQLite `Dictionary`, clean-room `serverdata.db` seeder, `serverstate.db` scheduler, event catalog loader, and custom Daily Theater store. |
| [`crates/idolfestive-protocol`](crates/idolfestive-protocol) | KLab signed request/response envelope codec, `UserModel`, and RPC wire structs. |
| [`crates/idolfestive-userdata`](crates/idolfestive-userdata) | WAL-mode `userdata.db` store, account provisioning, inventories, present box, moderation/bans, WAL-safe backup archives, and local crash/Unity telemetry storage. |
| [`crates/idolfestive-subsystem`](crates/idolfestive-subsystem) | Gameplay subsystems and router covering signed POST RPC endpoints, events, scouting, billing/exchange pass, missions, tower, and login campaigns. |
| [`crates/idolfestive-server`](crates/idolfestive-server) | Axum + Tokio server binary (`idolfestive`), static CDN & range server, Noise Control RPC listener, LAN discovery beacon, local telemetry sink/collector, and Web Admin UI. |
| [`crates/idolfestive-gui`](crates/idolfestive-gui) | GPUI Kit desktop control panel binary (`idolfestive-gui`). |
| [`crates/idolfestive-android-jni`](crates/idolfestive-android-jni) | JNI bridge (`libidolfestive_server_jni.so`) embedding the Rust server, local admin RPC, Noise client, and APK patcher into the Android app. |
| [`crates/idolfestive-bridge`](crates/idolfestive-bridge) | Android loopback HTTP router (`libIdolFestive.so`) for multi-server failover and live endpoint switching inside patched game APKs. |
| [`crates/idolfestive-main-shim`](crates/idolfestive-main-shim) | 16 KB page-aligned ELF trampoline (`libmain.so`) for Android 15/16 stock APKs. |
| [`crates/idolfestive-unpack`](crates/idolfestive-unpack) | Minimal `AAssetManager` config seeder (`libUnpackIdolFestive.so`). |
| [`android/`](android) | Android companion app (`server-app`), clean-room billing overlay source (`billing-overlay`), and stock APK delta manifest (`stock_patches`). |
| [`packaging/`](packaging) | Desktop/Windows/AppImage icons (`icons/`) and Linux AppImage `.desktop` / AppStream metadata (`linux/`). |
| [`scripts/`](scripts) | Cross-platform Python build/packaging tool (`idolfestive_build.py`), bridge wrapper, and Termux service helper (`termux-idolfestive.sh`). |

## Documentation

- [User & Operator Manual](MANUAL.md): Setup guide for data sources, desktop GUI, CLI administration, Android Standalone/Client modes, Linux AppImage, and APK patching
- [Troubleshooting Guide](TROUBLESHOOTING.md): Fixes for path errors, offline CDN 404s, LAN/USB pairing failures, Android OS limits, and APK patching issues
- [Offline & USB Guide](docs/OFFLINE_USB_GUIDE.md): Zero-internet `.tar` streaming and USB `adb reverse` deployment
- [Android Native Bridge & APK Guide](docs/android-bridge-apk.md): 16 KB page alignment, `libIdolFestive.so`, and `idolfestive_bridge.json` schema
- [Android / Termux Guide](docs/android-termux.md): Running `idolfestive` directly in Termux with `Termux:API`

## Development & Testing

```bash
# Run full Rust workspace unit and integration tests
cargo test --workspace

# Run Android companion app unit tests
cd android/server-app && ./gradlew testDebugUnitTest
```

## License & Ownership

- **Original code implementation:** Licensed under the [PolyForm Noncommercial License 1.0.0](LICENSE) (see also [NOTICE](NOTICE)). Commercial use is not permitted.
- **Third-party game assets and intellectual property:** All Love Live! School Idol Festival ALL STARS game clients, assets, databases, characters, music, artwork, and trademarks remain the sole property of their respective copyright holders. The PolyForm Noncommercial License 1.0.0 applies only to the original source code in this repository and does not grant any rights to copyrighted game materials or external data archives.
