# IdolFestive Manual

> **Strict Non-Monetization Notice:** This project must not be monetized in any way possible. It is a private preservation rework of how a Love Live! School Idol Festival ALL STARS (SIFAS) server runs. Do not charge for access, sell accounts or items, gate features behind payments, or redistribute copyrighted client assets or APKs.

This manual covers fetching external game data, configuring paths, running the desktop server and GUI, operating the Android companion app (`io.idolfestive.server`) in Standalone and Client modes, patching stock SIFAS APKs, and managing accounts, events, and backups.

---

## 1. Prerequisites and Building

### Desktop (Linux, macOS, Windows)

- Rust toolchain (Edition 2024 / Cargo)
- `adb` (Android Platform Tools) if you plan to push/install APKs or use USB port forwarding
- Optional: Java + Android build tools (`zipalign`, `apksigner`, or `keytool`) for APK signing workflows

Build release binaries:

```bash
cargo build --release -p idolfestive-server -p idolfestive-gui
```

Verify the workspace test suite:

```bash
cargo test --workspace
```

### Android Native Libraries and Companion APK

Install the ARM64 Android Rust target plus an Android NDK and SDK (API 35 for the companion app, JDK 17 for Gradle):

```bash
rustup target add aarch64-linux-android
python3 scripts/idolfestive_build.py doctor
```

Common `scripts/idolfestive_build.py` subcommands:

| Command | Output |
|---|---|
| `python3 scripts/idolfestive_build.py doctor` | Checks Rust, `aarch64-linux-android`, Android SDK/NDK, `javac`, `d8`, and packaging tools (use `python` on Windows). |
| `python3 scripts/idolfestive_build.py bridge` | Builds 16 KB aligned `android/arm64-v8a/libIdolFestive.so`, `libUnpackIdolFestive.so`, and `libmain.so`. |
| `python3 scripts/idolfestive_build.py billing-dex` | Compiles `android/billing-overlay/classes2.dex` from `android/billing-overlay/src/`. |
| `python3 scripts/idolfestive_build.py android-server-jni` | Cross-compiles 16 KB aligned `libidolfestive_server_jni.so`. |
| `python3 scripts/idolfestive_build.py android-server-apk --with-payloads --require-payloads` | Builds bridge `.so` files, `classes2.dex`, JNI, and the Android companion APK into `dist/android/idolfestive-server-debug.apk` (pass `--release-apk` for release). |
| `python3 scripts/idolfestive_build.py termux-deb` | Cross-compiles `idolfestive` and builds a Termux `aarch64` `.deb` package. |
| `python3 scripts/idolfestive_build.py appimage` | Stages `IdolFestive.AppDir` (bundling `idolfestive-gui`, `idolfestive`, icon, `.desktop`, and `libsqlite3`) and builds a Linux `.AppImage` via `appimagetool`. |

---

## 2. Fetching and Organizing External Data

`idolfestive` does not bundle copyrighted SIFAS game files. Download them from these preservation sources:

1. **CDN Assets (metapacks and `.tar` archives):**
   https://archive.org/download/ll-sifas-cdn-data
2. **Databases, manifests, `dictionary.json`, `stages/`, `event/`, and `daily_theater/`:**
   - https://github.com/arina999999997/harasho/tree/master/db
   - or the full archive: https://archive.org/details/harasho-master
3. **Server init JSONs (optional):**
   - `idolfestive` includes built-in clean-room defaults, so this download is optional. If you prefer pre-built SIFAS scouting, Exchange Shop, and wordlist JSONs, download them from https://archive.org/details/sifas_init_server_json.

### Expected Directory Contents

You can keep these folders inside your workspace root or anywhere else on disk and point to them explicitly in **Settings -> Data Paths** (or `config.json`):

| Logical Resource | Typical Contents | `config.json` Field |
|---|---|---|
| Global masterdata (`gl`) | `masterdata_a_en`, `masterdata_a_ko`, `masterdata_a_zh`, `masterdata_i_*`, `masterdata.db`, `dictionary_en_k.db`, `dictionary_en_v.db`, `asset_a_en.db`, etc. | `paths.gl_db_dir` |
| Japan masterdata (`jp`) | `masterdata_a_ja`, `masterdata_i_ja`, `masterdata.db`, `dictionary_ja_k.db`, `dictionary_ja_v.db`, `asset_a_ja.db`, etc. | `paths.jp_db_dir` |
| Encrypted static DBs | Version subdirectories such as `static/<master_version>/masterdata.db` and encrypted `dictionary_*.db` | `paths.static_dir` |
| Server init JSONs (optional) | Custom `gacha.json`, `trade.json`, `wordlist_gl.json`, `wordlist_jp.json` overrides (clean-room defaults are built in) | `paths.server_init_jsons_dir` |
| RSA keypair | `privatekey.pem` (mode `0600`) and `publickey.pem` | `paths.keys_dir` |
| Writable runtime DBs | `userdata.db`, `serverdata.db`, `serverstate.db`, `daily_theater_custom.db`, `backup/` | `paths.db_dir` |
| Offline CDN archive | Uncompressed `sifas-*-cdn-assets-*.tar` (or unpacked `meta*/` directory) | `local_cdn_path` |
| Optional gameplay content | `assets/event/` (Marathon/Mining event JSONs + `event_order.json`), `assets/daily_theater/`, `assets/stages/` | Checked under workspace `assets/` and alongside `assets_db_root` |

At least one region (`gl` or `jp`) must be present for the server to boot.

### Optional `server init jsons/` Overrides

You do **not** need an external `server init jsons/` folder to run `idolfestive`. On first boot (or `--rebuild-assets`), `serverdata.rs` synthesizes clean-room defaults directly in Rust from your loaded `masterdata.db`:

- **Scouting (`s_gacha`):** Tutorial Scouting (`999999`), All-Stars Scouting (`100001`, Star Gems + Scouting Tickets), per-school scouting banners (`100002`-`100004`), and UR Guaranteed Scouting (`100005`), with appeal art chosen dynamically from UR cards in your `masterdata.db`.
- **Exchange Shop (`s_trade`, `s_trade_product`):** Gold Exchange (`1200`, which also hosts the All Stars Pass Gold renewal offer) and School Idol Radiance Exchange (`1800`).
- **Word filter (`s_ng_word`):** Empty by default on private servers.

If you prefer pre-built SIFAS banners, a full Exchange Shop catalog, and word filters (or want to supply your own custom JSONs), download https://archive.org/details/sifas_init_server_json, extract it, point `paths.server_init_jsons_dir` (in **Settings -> Data Paths** or `config.json`) to that folder, and run `--rebuild-assets`:

| Optional File | Table Overridden in `serverdata.db` | Purpose |
|---|---|---|
| `gacha.json` | `s_gacha` | Custom scouting banners, draws, group links, and guarantees. |
| `trade.json` | `s_trade`, `s_trade_product` | Custom Exchange Shop categories, prices, and rewards. |
| `wordlist_gl.json` | `s_ng_word` | Blocked words for Global player names and bios. |
| `wordlist_jp.json` | `s_ng_word` | Blocked words for Japan player names and bios. |

Once `serverdata.db` has been seeded, editing custom JSON overrides only takes effect after deleting `serverdata.db` or running `./target/release/idolfestive --rebuild-assets`.

---

## 3. Configuring Paths and `config.json`

Automatic path crawling (`DataSourceMode::Auto`) is deprecated. The default and recommended mode is **Configured / local folders (`real`)**, where every path is configured explicitly.

### Using the Desktop GUI (Recommended)

1. Run `./target/release/idolfestive-gui --workspace-root .`.
2. On first launch, complete the Setup Wizard.
3. To configure or update directories at any time, open **Settings -> Data Paths**.
   - Each of the 6 path fields displays a live status badge (`Found`, `Default`, `Optional`, or `Missing`).
   - Use the folder picker beside any field, or click **Auto-fill from a folder...** to detect standard subfolders (`static`, `assets/db/gl`, `assets/db/jp`, `server init jsons`, keys) inside a chosen root directory.
   - Even if required directories are missing on startup, the GUI stays usable so you can open **Settings -> Data Paths** and fix them without editing JSON by hand.

### Example `config.json`

```json
{
  "server_address": "0.0.0.0:8080",
  "cdn_server": "idolfestive",
  "cdn_partial_file_capability": "mapped_file",
  "local_cdn_path": "/path/to/sifas-gl-cdn-assets-2d61e7b4e89961c7.tar",
  "cdn_fallback_enabled": false,
  "region_init_mode": "all",
  "paths": {
    "db_dir": "",
    "static_dir": "/path/to/static",
    "gl_db_dir": "/path/to/assets/db/gl",
    "jp_db_dir": "/path/to/assets/db/jp",
    "server_init_jsons_dir": "/path/to/server init jsons",
    "keys_dir": "/path/to/keys"
  }
}
```

- Set `cdn_server` to `"idolfestive"` to serve assets from your local `.tar` archive or unpacked directory.
- Leave `cdn_fallback_enabled` as `false` for strict offline mode (missing assets return 404 instead of contacting external hosts). Set it to `true` only if you want missing packs (such as an unarchived region) to fall back to `cdn_fallback_url`.
- If you prefer keeping game assets in a separate read-only directory tree without listing individual paths in `config.json`, pass `--data-mode symlink --reference-root /path/to/external/data`.

---

## 4. Generating RSA Keys and Setting Up Web Admin

### Generate Your Own RSA Keypair

Never reuse a shared public keypair on a private instance. Generate a fresh 1024-bit RSA keypair (matches stock SIFAS in-place XML length; 2048-bit is also supported via `--key-bits 2048`):

```bash
./target/release/idolfestive --generate-keys
```

This writes `privatekey.pem` (permissions `0600`) and `publickey.pem` in your configured `paths.keys_dir` (or workspace root if unset). You can also generate or rotate keys directly from the **Setup Wizard**, **Settings -> Data Paths**, **APK Patcher** in `idolfestive-gui`, or on Android inside **Home** / **Patcher**. Any existing `.pem` files are backed up first. Keep the same keypair on every `idolfestive` host you want a single patched game APK to connect to.

### Configure Web Admin Credentials (Desktop / Server Hosts Only)

Web Admin is locked by default until you set an Argon2id password hash via the CLI or Desktop GUI:

```bash
# Interactive password prompt
./target/release/idolfestive --set-webadmin-password --webadmin-user admin

# Disable Web Admin again
./target/release/idolfestive --disable-webadmin
```

Web Admin runs at `http://<server_address>/webui/admin/` and uses Argon2id verification plus self-hosted ALTCHA SHA-256 Proof-of-Work. Web Admin is intentionally omitted from the Android companion APK.

> **Security note on exposing endpoints:** Keep the HTTP server, Web Admin, and Control RPC (`8081`) on localhost, USB (`adb reverse`), LAN, or a private VPN/tunnel whenever possible. Exposing admin or control ports directly to the public internet is discouraged due to automated scanners and bots.

---

## 5. Running the Server

### Desktop Control Panel (`idolfestive-gui`)

Launch the GUI and control the server from **Overview** or **Connect Phone**:

```bash
./target/release/idolfestive-gui --workspace-root .
```

Headless snapshot verification (checks DB load and exits without opening a window):

```bash
./target/release/idolfestive-gui --check-snapshot --region-mode en
```

### Server CLI & Portable Daemon (`idolfestive`)

Verify configuration, masterdata, offline CDN coverage, and memory usage without opening a listening socket:

```bash
./target/release/idolfestive --check --json-report
```

Start in the foreground:

```bash
# Load all available regions (GL + JP)
./target/release/idolfestive --region-mode all

# Load only Global English (lower RAM usage)
./target/release/idolfestive --region-mode en

# Load only Japan
./target/release/idolfestive --region-mode jp
```

Manage the portable background daemon (no `systemd` required):

```bash
./target/release/idolfestive --daemon
./target/release/idolfestive --daemon-status --json-report
./target/release/idolfestive --daemon-logs
./target/release/idolfestive --daemon-restart
./target/release/idolfestive --daemon-stop
```

Other maintenance flags:

- `--bind <addr:port>`: Override `server_address` for this run.
- `--rebuild-assets`: Rebuild `serverdata.db` from masterdata and init JSONs.
- `--reset-server`: Reset `serverstate.db` (scheduled tasks and active events).
- `--audit-apk <path>`: Inspect a SIFAS APK's server URL, RSA key match, Firebase libraries, and DEX telemetry hooks.

---

## 6. Desktop Control Panel Overview

The sidebar groups controls into three areas:

- **Runtime:**
  - **Connect Phone:** One-click Wi-Fi pairing with the Android companion app and one-click game APK patching/install.
  - **Overview:** Process memory (`VmRSS`), database load timing, offline and USB independence checklist, and Start / Restart / Stop daemon buttons.
  - **Data Sources:** Inspect every `[ACCEPT]` / `[SKIP]` path decision and switch region initialization mode.
  - **HTTP Traffic:** Live request/response inspector for game RPC calls.
  - **ADB & Devices:** Detect connected USB/Wi-Fi devices and apply `adb reverse tcp:8080 tcp:8080` (with optional auto-reverse on server start).
  - **Runtime Logs:** Tail of `runtime_server.log`.
- **Game & Accounts:**
  - **Game Catalog:** Browse loaded cards, members, and live songs.
  - **Accounts:** Create accounts, edit currencies, toggle All Stars Pass (`free_auto` vs `in_game_exchange`), send Present Box gifts, inspect receipts, and manage bans or session kicks.
  - **Notices:** Edit in-game news notices, server-wide Caution rules, and official/custom Daily Theater entries.
  - **Live Events:** Browse the event catalog, start or stop Marathon and Mining events, inspect live leaderboards, and toggle Limited Scouting banners.
  - **Backups:** Create, verify, and restore WAL-safe SQLite snapshots (user databases only).
- **System:**
  - **APK Patcher:** Inspect, patch, align (16 KB), sign, and install SIFAS APKs.
  - **Process & IRQ:** Host CPU, memory, and I/O telemetry on Linux.
  - **Settings:** Four tabs covering **General** (theme, Setup Wizard relaunch), **Data Paths** (explicit folder overrides), **Remote & Web Admin** (Noise Control RPC port `8081`, authorized Android clients, LAN pairing scanner, Web Admin credentials), and **Telemetry** (local crash and Unity error report sink/collector).
  - **Help & Resources:** Quick references inside the app.

---

## 7. Android Companion App (`io.idolfestive.server`)

The Android app runs in either **Standalone Mode** or **Client Mode**. You can switch modes in the app's **Settings** screen.

### Installing the APK

Because this project is self-built and not registered with Play Store verification, install `dist/android/idolfestive-server-debug.apk` (or your signed release APK) using one of these methods:

- **ADB (recommended):** `adb install -r dist/android/idolfestive-server-debug.apk`
- **Shizuku:** Install through a Shizuku-enabled installer on-device.
- **Direct sideload:** Accept Android's standard unknown-sources / unverified app confirmation prompt.

During initial setup on Android, grant **Notifications** (required for the foreground server service) and set **Battery** to **Unrestricted** so Android does not pause the server while SIFAS is in the foreground.

### Standalone Mode (Host Directly on Your Phone)

Standalone Mode runs the Rust `idolfestive` engine in-process via `libidolfestive_server_jni.so` using internal app storage (`/data/data/io.idolfestive.server/files/...`) to avoid slow Android FUSE / SDCard I/O.

1. Open **Settings** -> **Asset Import** in the app.
2. Filter by **All**, **Core**, **Global** (`en`/`ko`/`zh`), or **Japan** (`ja`) to import:
   - Core files: `privatekey.pem`, `publickey.pem`, `server init jsons`, optional `sifas-*-cdn-assets-*.tar`, and optional event/daily theater/stages archives.
   - Global (`gl`) and/or Japan (`jp`) masterdata, dictionaries, and encrypted static DBs.
3. Return to **Home**, confirm the readiness chips (including GL and JP Masterdata status), choose local `.tar` CDN or external CDN fallback in **Manage -> CDN & Config**, and tap **Start Server**.
4. Use **Manage** to administer Accounts, Notices, Events (including Event Catalog), Catalog, CDN & Config, Backups, and Logs locally.
5. **Backups:** Backups exported from Android include only user-owned runtime databases (`userdata.db`, `serverstate.db`, `config.json`) and exclude copyrighted game assets for compliance.

### Client Mode (Control a Desktop / Linux Server)

Client Mode connects to your desktop `idolfestive` server over the encrypted Noise (`Noise_IKpsk2`) Control RPC protocol (default port `8081`).

#### Option A: Wireless LAN Handshake Pair (Recommended, Zero Copy-Paste)

1. Connect your phone and desktop PC to the same Wi-Fi / LAN.
2. Open the Android app in **Client Mode** (it begins announcing itself for pairing, or tap **Ready to Pair** on the pairing screen).
3. On your desktop PC, open `idolfestive-gui` -> **Connect Phone** and click **Find & Pair My Phone** (or use **Settings -> Remote & Web Admin -> Scan WLAN for Android APKs**).
   - The desktop GUI enables Control RPC on `0.0.0.0:8081`, starts or restarts the server if needed, and discovers your phone over UDP `18090`/`18091` (multicast `239.255.77.89`).
4. Confirm the **6-digit SAS code** matches on both phone and PC, then tap **Trust & Accept**.
5. Once paired, the app trusts your server's cryptographic key. If your router later reassigns your PC's LAN IP or you connect through an SSH/VPN/exposed tunnel, you only update the host override without re-pairing.

#### Option B: USB Control Tunnel

If Wi-Fi discovery is blocked by router isolation:

```bash
adb reverse tcp:8081 tcp:8081
```

Then switch the endpoint host in the Android app to `127.0.0.1` and port `8081`.

> **Note on data directories in Client Mode:** File paths (`static/`, masterdata, `local_cdn_path`, `assets/event/`) are owned by the desktop server. If Client Mode reports missing data directories or an empty event catalog, configure those paths on the desktop in `idolfestive-gui` (**Settings -> Data Paths**) and restart the desktop server.

---

## 8. Patching the SIFAS Game APK

**Recommended base APK:** Start from a clean stock **SIFAS GL 3.12.0** APK obtained from **APKPure** (no external download link is included here).

The patch manifest for stock GL 3.12.0 is already included in the repository:

- [`android/stock_patches/gl_3.12.0.delta.json`](android/stock_patches/gl_3.12.0.delta.json) (onboard in git): SHA-256 verified offset-delta manifest covering the EOS screen bypass (`libil2cpp.so`) and crash fix (`libunity.so`), while preserving the 64 KB-aligned stock `libPenguin.so`. Contains zero copyrighted binaries.
- **Built locally from onboard source (gitignored binaries):**
  - `android/arm64-v8a/` (`libIdolFestive.so`, `libUnpackIdolFestive.so`, `libmain.so`): build with `python3 scripts/idolfestive_build.py bridge`.
  - `android/billing-overlay/classes2.dex` (optional Private Exchange billing overlay): build with `python3 scripts/idolfestive_build.py billing-dex`.

You can patch the stock APK from the desktop GUI (**Connect Phone** or **APK Patcher**), the CLI example (`cargo run -p idolfestive-clientdb --example patch_apk`), or directly on Android inside the companion app's **Patcher** tab (signed in-process with Google `apksig`).

### What the Patcher Does

1. Patches `global-metadata.dat` with your server URL(s) and embeds your own `publickey.pem` XML key.
2. Applies the clean-room stock delta manifest (`android/stock_patches/gl_3.12.0.delta.json`) to resolve EOS startup crashes on stock 3.12.0 builds.
3. Strips legacy 32-bit `armeabi-v7a` / incompatible Firebase native libraries and any legacy `assets/idolfestive.zip`.
4. Injects the modular Rust bridge (`libIdolFestive.so`, `libUnpackIdolFestive.so`, `libmain.so` shim) with 16 KB page alignment for Android 15/16.
5. Optionally injects the clean-room Private Exchange billing overlay (`classes2.dex`) when `subscription_mode` is set to `in_game_exchange`.
6. Redirects analytics/telemetry endpoints to your server's local sink/collector.
7. Runs `zipalign` and signs the output APK with v1/v2/v3 signatures.

### Multi-Server Switching Inside the Patched Game

When patched with the Rust bridge, you can enter multiple comma-separated server URLs (for example `http://192.168.1.50:8080, http://127.0.0.1:8080`). On launch, the bridge races all enabled URLs and connects to the fastest healthy server. While the game is running, open `http://127.0.0.1:18088/_bridge/` in your phone browser to inspect latency, pin a specific server, or add/remove endpoints without re-patching.

For detailed bridge configuration, see [docs/android-bridge-apk.md](docs/android-bridge-apk.md).

---

## 9. Moderation, Live Ops, and Backups

### CLI Moderation Commands

```bash
# Suspend an account for 7 days (rotates session key immediately)
./target/release/idolfestive --ban-user 123456789 --ban-duration 7d --ban-kind full --ban-reason "Rule violation"

# Send a non-blocking warning caution instead of a full ban
./target/release/idolfestive --ban-user 123456789 --ban-duration 24h --ban-kind warning --ban-reason "Please review server rules"

# Kick an active session without banning
./target/release/idolfestive --kick-user 123456789

# Ban or unban by IP, or list all active bans
./target/release/idolfestive --ban-ip 203.0.113.10 --ban-duration 30d
./target/release/idolfestive --unban-user 123456789
./target/release/idolfestive --list-bans
```

Duration formats accepted by `--ban-duration`: `permanent`, `30m`, `1h`, `24h`, `7d`, `30d`, or raw seconds.

### All Stars Pass Modes

Configure `subscription_mode` in **Settings** or `config.json`:

- `free_auto` (default): Activates All Stars Pass automatically for every player with a persisted join date.
- `in_game_exchange`: Players purchase or renew 30-day passes in the Exchange Shop using Gold or Member Coins, progressing naturally through Bronze to Rainbow tiers.

### Backups

Create and verify WAL-safe snapshots from **Backups** in `idolfestive-gui`, **Manage -> Backups** in the Android app, or Web Admin. Snapshots are written under `backup/` (or `paths.db_dir/backup/`) and back up runtime SQLite databases (`userdata.db`, `serverstate.db`, `daily_theater_custom.db`) without duplicating copyrighted game assets.

---

## 10. Running on Android via Termux

If you prefer a terminal-managed server on Android instead of the Standalone APK, `idolfestive` detects Termux automatically and ships `scripts/termux-idolfestive.sh` plus `.deb` packaging. See [docs/android-termux.md](docs/android-termux.md) for the full Termux + `Termux:API` setup.

---

## License & Ownership

- **Original code implementation:** Licensed under the [PolyForm Noncommercial License 1.0.0](LICENSE) (see also [NOTICE](NOTICE)). Commercial use is not permitted.
- **Third-party game assets and intellectual property:** All Love Live! School Idol Festival ALL STARS game clients, assets, databases, characters, music, artwork, and trademarks remain the sole property of their respective copyright holders. The PolyForm Noncommercial License 1.0.0 covers only the original source code in this repository and grants no rights to copyrighted game materials or external archives.
