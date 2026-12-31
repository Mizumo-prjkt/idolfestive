# idolfestive

> **Strict Non-Monetization Notice:** This project must not be monetized in any way possible. Do not charge for access, sell accounts or in-game currency, gate features behind donations or paywalls, run paid hosting, or redistribute copyrighted game assets or APKs. `idolfestive` was built as an attempt to rework how a Love Live! School Idol Festival ALL STARS (SIFAS) private server should run: lean on resources, offline-capable, transparent about where data lives, and controllable without needing an embedded web panel inside a phone app.

Rust private server and control suite for Love Live! School Idol Festival ALL STARS (SIFAS). It includes a standalone server binary (`idolfestive`), a native GPUI desktop control panel (`idolfestive-gui`), an Android server/client companion app (`io.idolfestive.server`), modular Rust Android bridge libraries for slimming and patching stock SIFAS APKs, and Termux packaging tools.

## Required External Data Sources

No copyrighted game files, masterdata databases, or APKs are bundled in this repository. Before running the server, fetch the required external archives yourself:

- **Assets (CDN metapacks and `.tar` archives):** https://archive.org/download/ll-sifas-cdn-data
- **Database (masterdata DBs, `dictionary.json`, `stages/`, `event/`, and `daily_theater/`):** https://github.com/arina999999997/harasho/tree/master/db or https://archive.org/details/harasho-master
- **Server init JSONs (optional):** Built-in clean-room Rust defaults automatically generate Tutorial Scouting, permanent All-Stars / school / UR-guaranteed scouting banners, and Gold + Radiance Exchange Shop entries directly from your loaded `masterdata.db`. If you prefer pre-built SIFAS init JSONs (`gacha.json`, `trade.json`, `wordlist_gl.json`, `wordlist_jp.json`), you can optionally fetch them from https://archive.org/details/sifas_init_server_json and point `paths.server_init_jsons_dir` to that folder. See [MANUAL.md](MANUAL.md#optional-server-init-jsons-overrides).
- **Game client APK (bring your own):** Download a clean stock SIFAS GL 3.12.0 APK from APKPure (no direct download link is provided here) and patch it with the built-in APK Patcher. The repo already includes the clean-room stock delta manifest at [`android/stock_patches/gl_3.12.0.delta.json`](android/stock_patches/gl_3.12.0.delta.json) (no copyrighted binaries bundled).

Once downloaded, keep the files anywhere convenient on your machine and point `idolfestive` to them during the Setup Wizard or under **Settings -> Data Paths** in `idolfestive-gui` (or directly in `config.json`). See [MANUAL.md](MANUAL.md) for the exact folder layout.

## What Ships in This Repository

- **Private server (`idolfestive`):** Implements the signed KLab RPC protocol (`HMAC-SHA1`, RSA OAEP-SHA1/PKCS1v15/PSS, `HwdKeyset` stream cipher), flat-array `KlabDict` wire format, Global (`en`/`ko`/`zh`) and Japan (`ja`) masterdata regions, Story and Exchange events with live leaderboards, Limited Scouting banners, Daily Theater (official and custom), Login Bonus and Birthday campaigns, and All Stars Pass modes (`free_auto` or `in_game_exchange`).
- **Desktop control panel (`idolfestive-gui`):** Native GPUI application with a 9-step first-run Setup Wizard, one-click phone pairing (**Connect Phone**), explicit **Data Paths** management, offline readiness checks, HTTP traffic inspection, ADB USB reverse management, accounts and moderation tools, notice and live event editors, WAL-safe backups, local crash telemetry inspection, and a built-in SIFAS APK patcher.
- **Android companion app (`android/server-app`, package `io.idolfestive.server`):** Material 3 Expressive Android app supporting two modes without embedding a web dashboard:
  - **Standalone Mode:** Hosts the SIFAS server directly inside Android internal app storage (`/data/data/...`) with SAF asset importing for Core, Global, and Japan data, local `.tar` or external CDN delivery, and on-device stock APK patching.
  - **Client Mode:** Controls a desktop or Linux `idolfestive` server over an encrypted Noise (`Noise_IKpsk2`) Control RPC protocol with zero-copy-paste Wireless LAN Handshake Pairing and 6-digit SAS verification.
- **Web Admin and player portal:** Built into `idolfestive` (desktop/server hosts only, excluded from the Android APK) with Argon2id password hashing and self-hosted ALTCHA SHA-256 Proof-of-Work.
- **Offline `.tar` CDN streaming:** Serves the 20+ GB SIFAS asset library directly from uncompressed `sifas-*-cdn-assets-*.tar` archives using header offset indexing, without extracting tens of thousands of files to disk.
- **Android 15/16 (16 KB page size) bridge libraries:** Modular Rust native libraries (`libIdolFestive.so`, `libUnpackIdolFestive.so`, `libmain.so` shim) and a clean-room Private Exchange billing DEX overlay for patching stock SIFAS APKs.

## Workspace Layout

| Path | Role |
|---|---|
| [`crates/idolfestive-core`](crates/idolfestive-core) | Runtime config, explicit path resolver (`ResolvedPaths`), KLab crypto, `KlabDict` wire format, Argon2id/ALTCHA auth, Noise Control RPC & LAN pairing, daemon IPC, ADB helpers, HTTP log, and Linux system monitor. |
| [`crates/idolfestive-clientdb`](crates/idolfestive-clientdb) | Binary `masterdata_*` manifest parser/serializer, chunked client DB verifier/rekeyer, `asset_{a,i}_{lang}.db` indexer, `.tar` `LocalCdnStore`, and streaming SIFAS APK inspector/patcher. |
| [`crates/idolfestive-gamedata`](crates/idolfestive-gamedata) | Region-shared `SharedMasterdata`, lazy SQLite `Dictionary`, `serverdata.db` seeder/loader, `serverstate.db` scheduler, event catalog loader, and custom Daily Theater store. |
| [`crates/idolfestive-protocol`](crates/idolfestive-protocol) | KLab signed request/response envelope codec, `UserModel`, and RPC wire structs. |
| [`crates/idolfestive-userdata`](crates/idolfestive-userdata) | WAL-mode `userdata.db` store, account provisioning, inventories, present box, moderation/bans, WAL-safe backup archives, and local crash/Unity telemetry store. |
| [`crates/idolfestive-subsystem`](crates/idolfestive-subsystem) | Gameplay subsystems and router for signed POST RPC endpoints, events, scouting, billing/exchange pass, missions, tower, and login campaigns. |
| [`crates/idolfestive-server`](crates/idolfestive-server) | Axum + Tokio server binary (`idolfestive`), static CDN & range server, Noise Control RPC listener, LAN discovery beacon, local telemetry sink/collector, and Web Admin UI. |
| [`crates/idolfestive-gui`](crates/idolfestive-gui) | GPUI Kit desktop control panel binary (`idolfestive-gui`). |
| [`crates/idolfestive-android-jni`](crates/idolfestive-android-jni) | JNI bridge (`libidolfestive_server_jni.so`) embedding the Rust server, local admin RPC, Noise client, and APK patcher into the Android companion app. |
| [`crates/idolfestive-bridge`](crates/idolfestive-bridge) | Android loopback HTTP router (`libIdolFestive.so`) for multi-server failover and live endpoint switching inside patched game APKs. |
| [`crates/idolfestive-main-shim`](crates/idolfestive-main-shim) | 16 KB page-aligned ELF constructor shim (`libmain.so` compat) for Android 15/16 devices. |
| [`crates/idolfestive-unpack`](crates/idolfestive-unpack) | Minimal `AAssetManager` config seeder (`libUnpackIdolFestive.so`) replacing legacy zip extraction. |
| [`android/`](android) | Android companion app (`server-app`), clean-room billing overlay source (`billing-overlay`), and stock APK delta manifest (`stock_patches`). |
| [`scripts/`](scripts) | Stdlib-only Python build/packaging tool (`idolfestive_build.py`), bridge build wrapper, and Termux service helper (`termux-idolfestive.sh`). |

## Quick Start

### 1. Build the desktop server and control panel

```bash
cargo build --release -p idolfestive-server -p idolfestive-gui
```

Outputs are placed at `target/release/idolfestive` and `target/release/idolfestive-gui`.

### 2. Fetch data and configure paths

Download the CDN assets and database files from the [Required External Data Sources](#required-external-data-sources) above, then launch the desktop control panel:

```bash
./target/release/idolfestive-gui --workspace-root .
```

On first launch, the Setup Wizard walks through the non-monetization agreement, data directory selection, network binding, optional APK patching, and theme preference. You can change any folder path later under **Settings -> Data Paths**.

### 3. Generate keys and verify readiness (optional CLI flow)

```bash
# Generate your own RSA keypair (privatekey.pem + publickey.pem)
./target/release/idolfestive --generate-keys

# Verify config, databases, masterdata, and local CDN without binding a port
./target/release/idolfestive --check --json-report

# Start in the foreground or as a detached daemon
./target/release/idolfestive --region-mode en
./target/release/idolfestive --daemon
```

### 4. Build Android artifacts (optional)

Inspect your local Android NDK/SDK toolchain and build the companion app or bridge libraries with `scripts/idolfestive_build.py`:

```bash
python3 scripts/idolfestive_build.py doctor
python3 scripts/idolfestive_build.py bridge
python3 scripts/idolfestive_build.py billing-dex
python3 scripts/idolfestive_build.py android-server-apk
```

### 5. Run tests

```bash
cargo test --workspace
```

## Documentation

- [User & Operator Manual](MANUAL.md): Complete setup guide for data sources, desktop GUI, CLI administration, Android Standalone/Client modes, and APK patching
- [Troubleshooting Guide](TROUBLESHOOTING.md): Fixes for path errors, offline CDN 404s, LAN/USB pairing failures, Android OS limits, and APK patching issues
- [Offline & USB Guide](docs/OFFLINE_USB_GUIDE.md): Zero-internet `.tar` streaming and USB `adb reverse` deployment
- [Android Native Bridge & APK Guide](docs/android-bridge-apk.md): 16 KB page alignment, `libIdolFestive.so`, and `idolfestive_bridge.json` schema
- [Android / Termux Guide](docs/android-termux.md): Running `idolfestive` directly in Termux with `Termux:API`

## License & Ownership

- **Original code implementation:** Strictly licensed under the [Apache License 2.0](LICENSE).
- **Third-party game assets and intellectual property:** All Love Live! School Idol Festival ALL STARS game clients, assets, databases, characters, music, artwork, and trademarks remain the sole property of their respective copyright holders. The Apache 2.0 license applies only to the original source code in this repository and does not grant any rights to copyrighted game materials or external data archives.
