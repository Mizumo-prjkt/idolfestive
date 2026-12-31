# IdolFestive Troubleshooting Guide

Use this guide to diagnose startup failures, missing data paths, offline CDN errors, Android pairing problems, and APK patching issues.

---

## 1. Startup and Missing Data Directory Errors

### `real-static mode requires local non-symlink ...` or `no masterdata locale folder found`

**Cause:** `idolfestive` defaults to strict explicit path resolution (`real`). Auto-crawling legacy directories is deprecated, so the server refuses to start when `static/`, `assets/db/gl` (or `jp`), `server init jsons/`, or `privatekey.pem` / `publickey.pem` cannot be found.

**Fix:**
1. Download the required database files from https://github.com/arina999999997/harasho/tree/master/db or https://archive.org/details/harasho-master.
2. Open `idolfestive-gui` -> **Settings -> Data Paths**.
3. Use **Auto-fill from a folder...** or set each directory individually (`static_dir`, `gl_db_dir`, `jp_db_dir`, `server_init_jsons_dir`, `keys_dir`, and optional `db_dir`).
4. If you have not generated keys yet, run `./target/release/idolfestive --generate-keys` or generate them in **APK Patcher**.
5. Save settings and run `./target/release/idolfestive --check --json-report` to verify every `[ACCEPT]` line.

### Android Client Mode reports missing files or empty directories

**Cause:** In Client Mode, the Android app is only a remote controller; all masterdata, static DBs, CDN `.tar` archives, and event JSONs live on the desktop/Linux host.

**Fix:** Configure the missing directories on the desktop machine in `idolfestive-gui` -> **Settings -> Data Paths** (or `config.json`), restart `idolfestive`, then tap **Reload** in the Android app.

### Scouting banners or Exchange Shop are empty after an old boot, or custom `gacha.json` / `trade.json` changes do not apply

**Cause:** `server init jsons/` is completely optional (built-in clean-room defaults are synthesized automatically from `masterdata.db`), and `idolfestive` only seeds `s_gacha`, `s_trade`, and `s_ng_word` when those tables in `serverdata.db` are empty. An old `serverdata.db` created before defaults existed, or before you edited custom JSON overrides, will not re-seed automatically.

**Fix:** Re-seed `serverdata.db` by running `./target/release/idolfestive --rebuild-assets` (or removing `serverdata.db` while the server is stopped). If you want pre-built SIFAS `gacha.json`, `trade.json`, and `wordlist_*.json` instead of the built-in clean-room defaults, download https://archive.org/details/sifas_init_server_json, point `paths.server_init_jsons_dir` to it, and run `--rebuild-assets`.

### `JpOnly mode` fails to start

**Cause:** `--region-mode jp` (or `region_init_mode: "jp"`) strictly requires a valid Japan masterdata directory (`paths.jp_db_dir` or `assets/db/jp`).

**Fix:** Either import/configure your `jp` masterdata folder, or switch `region_init_mode` to `"en"` or `"all"`.

---

## 2. Offline CDN and Asset Download Issues

### Game logs in fine, then stalls or returns 404 during bulk asset download

**Cause:** Either `local_cdn_path` is empty/wrong, `cdn_server` still points to an unreachable external URL, or `cdn_fallback_enabled` is `false` while a requested region pack is missing locally.

**Fix:**
1. Download the uncompressed CDN `.tar` archive from https://archive.org/download/ll-sifas-cdn-data.
2. In `config.json` (or `idolfestive-gui` -> **Overview** / **Settings**), set:
   - `cdn_server`: `"idolfestive"`
   - `cdn_partial_file_capability`: `"mapped_file"`
   - `local_cdn_path`: full path to `sifas-*-cdn-assets-*.tar` (or unpacked `meta*/` directory).
3. Check coverage with `GET http://127.0.0.1:8080/api/offline-readiness` or click **Index asset DBs** in **Overview**.
4. If you only have the GL `.tar` archive locally but also want to test JP packs over the internet, enable `cdn_fallback_enabled: true`.

### Game complains about "No network connection" while playing offline over USB

**Cause:** Even with `adb reverse tcp:8080 tcp:8080` active, Unity checks Android's `ConnectivityManager.getActiveNetworkInfo()`. In full Airplane Mode with Wi-Fi and mobile data both off, Android reports `NotReachable` and Unity refuses to start bulk downloads before opening any socket.

**Fix:** Keep Wi-Fi connected to an offline local router (no internet required), or enable USB tethering so Android reports an active network interface while all game traffic stays on `localhost:8080`.

---

## 3. Android Client Mode Pairing and Control RPC Issues

### `connection refused by <IP>:8081`

**Cause:** Control RPC is disabled, bound only to `127.0.0.1:8081`, or the server was not restarted after changing `control_rpc_address`.

**Fix:**
1. On desktop, open `idolfestive-gui` -> **Connect Phone** (which configures `0.0.0.0:8081` automatically) or **Settings -> Remote & Web Admin**.
2. Confirm **Enable Control RPC** is on and bind address is `0.0.0.0:8081` for Wi-Fi/LAN access.
3. Save settings and **Restart** the server.
4. Allow TCP port `8081` through your desktop firewall (for example `sudo ufw allow 8081/tcp` on Ubuntu/Debian or `firewall-cmd --add-port=8081/tcp` on Fedora).

### `No WLAN servers replied` or desktop scan cannot find the Android APK

**Cause:** UDP discovery packets on ports `18090` / `18091` or multicast `239.255.77.89` are blocked by the host firewall, a VPN, or router AP/client isolation (common on guest Wi-Fi networks).

**Fix:**
1. Confirm both devices are on the same non-guest Wi-Fi subnet and disconnect active VPNs temporarily during pairing.
2. Allow UDP `18090`, UDP `18091`, and TCP `18090` (pairing handshake) on your desktop firewall.
3. Tap **Ready to Pair** on the phone first, then click **Find & Pair My Phone** on the desktop.
4. If your router strictly blocks LAN peer-to-peer traffic, connect the phone via USB and tunnel Control RPC instead:
   ```bash
   adb reverse tcp:8081 tcp:8081
   ```
   Then set the host override in the Android app to `127.0.0.1` port `8081`.

### `malformed request JSON: unknown variant 'get_catalog_summary'` (or `get_account_detail`, `get_notice_profile`)

**Cause:** Your Android APK is speaking RPC v2, but the running desktop `idolfestive` daemon is an older binary built before RPC v2 parity was added.

**Fix:** Rebuild and restart the desktop server binary so both sides match:
```bash
./target/release/idolfestive --daemon-stop
cargo build --release -p idolfestive-server -p idolfestive-gui
```
Then restart the server from `idolfestive-gui` or CLI.

### `Event Catalog (0)` in Client Mode or Standalone Mode

**Cause:**
- In **Client Mode**: either the desktop server has no `assets/event/` directory (with `marathon/`, `mining/`, and `event_order.json`), or the desktop server needs a restart after placing event files.
- In **Standalone Mode**: event files have not been imported yet via **Settings -> Asset Import**, or the standalone server needs a restart to reload its registry.

**Fix:** Verify `assets/event/` exists on the host (from `harasho`), restart the server, and tap **Reload** in **Manage -> Events -> Catalog**.

### Router changed PC's LAN IP after pairing

**Fix:** You do not need to re-pair. Because Client Mode pins the server's cryptographic key, open the Android app's connection settings and update only the host IP override (or switch to your tunnel hostname).

---

## 4. Android Companion App (Standalone Mode and OS Restrictions)

### Android blocks installation with an "unverified developer" / Play Protect warning

**Cause:** Self-built APKs are signed with your local debug or release keystore rather than a Google Play developer account.

**Fix:** Install via ADB (`adb install -r dist/android/idolfestive-server-debug.apk`), install through Shizuku, or confirm Android's local sideload prompt.

### Background server stops mid-live or Android kills the process (Phantom Process Killer)

**Cause:** Android 12+ enforces strict background process limits (Phantom Process Killer) and Doze battery restrictions.

**Fix:**
1. In Android Settings, set **Battery** to **Unrestricted** for `IdolFestive Server` (and for `Termux` if using Termux).
2. Ensure **Notifications** permission is granted so the persistent foreground service stays active.
3. On Android 12/13/14 devices with aggressive phantom process termination (mainly relevant when running child processes in Termux), disable child process restrictions via ADB or Shizuku:
   ```bash
   adb shell "/system/bin/device_config set_sync_disabled_for_tests persistent"
   adb shell "/system/bin/device_config put activity_manager max_phantom_processes 2147483647"
   adb shell settings put global settings_enable_monitor_phantom_procs false
   ```
   (On Android 14+, you can also enable **Disable child process restrictions** inside **Developer Options**.)

### Slow asset loading or missing permissions on Android SDCard / `/sdcard`

**Cause:** Android FUSE storage layers add heavy overhead for SQLite WAL files and random-access reads.

**Fix:** Always import files through the app's **Settings -> Asset Import** SAF picker so they are stored inside internal `/data/data/io.idolfestive.server/files/` ext4 storage.

### Only Global assets appear in Standalone Mode (Japan region missing)

**Fix:** Open **Settings -> Asset Import** in the Android app and switch the region filter pill from **Global** to **Japan** (or **All**) to import `jp` masterdata, dictionaries, and static DBs. Check the **JP Masterdata** readiness chip on the **Home** screen before starting the server.

---

## 5. SIFAS Game APK Patching and In-Game Errors

### Stock delta patch mismatch or missing patch manifest

**Cause:** The onboard manifest [`android/stock_patches/gl_3.12.0.delta.json`](android/stock_patches/gl_3.12.0.delta.json) strictly verifies file sizes and SHA-256 hashes for stock **SIFAS GL 3.12.0** (recommended source: clean stock APK from APKPure, no external download link provided). Modified, repacked, or different-version APKs will fail the hash check.

**Fix:** Use a clean, unmodified stock SIFAS GL 3.12.0 APK and confirm `android/stock_patches/gl_3.12.0.delta.json` is present in your workspace.

### RSA signature or handshake failure right after game startup

**Cause:** The `<RSAKeyValue>` embedded inside the game APK does not match the `privatekey.pem` / `publickey.pem` loaded by `idolfestive`.

**Fix:** Audit the APK against your active workspace keypair:
```bash
./target/release/idolfestive --audit-apk path/to/patched.apk
```
Confirm `server_rsa_matches` is `true`. If not, re-patch the APK with **Embed server publickey.pem** enabled (or copy the matching keypair to your server).

### `INSTALL_FAILED_UPDATE_INCOMPATIBLE` when installing the patched APK

**Cause:** A previously installed SIFAS APK signed with a different certificate (stock KLab signature or a different keystore) is already on the device.

**Fix:** Uninstall the old SIFAS package first, then install your newly signed APK. (Back up any account transfer codes or server `userdata.db` first; uninstalling the client does not delete accounts stored on your server.)

### Crash on launch on Android 15 / 16 devices (16 KB page size)

**Cause:** Native `.so` libraries were not built with 16 KB ELF alignment or were stored compressed inside the APK.

**Fix:**
1. Rebuild the bridge and shim libraries using `python3 scripts/idolfestive_build.py bridge` (which configures 16 KB page alignment and updates `android/arm64-v8a/`).
2. Re-patch with **Rust bridge `.so` interceptor** enabled so `libIdolFestive.so`, `libUnpackIdolFestive.so`, and `libmain.so` are stored uncompressed and `zipalign`-aligned.

### Private Exchange billing overlay is skipped during patching

**Cause:** `android/billing-overlay/classes2.dex` is a build artifact excluded from git and has not been compiled locally yet.

**Fix:** Compile it once from the repository root:
```bash
python3 scripts/idolfestive_build.py billing-dex
```
Then re-run the APK patcher.

### USB game connection fails (`localhost:8080` unreachable from phone)

**Fix:** Re-apply the ADB reverse rule and verify it is listed:
```bash
adb reverse tcp:8080 tcp:8080
adb reverse --list
```
Enable **Auto-reverse on server start** in `idolfestive-gui` -> **ADB & Devices** so the tunnel is recreated automatically whenever the server starts.

---

## 6. Web Admin and Auth Issues

### Web Admin shows "disabled" or rejects login

**Cause:** Web Admin stays locked until credentials are set via CLI or Desktop GUI.

**Fix:**
```bash
./target/release/idolfestive --set-webadmin-password --webadmin-user admin
```
Restart or reload the server if needed, then sign in at `http://127.0.0.1:8080/webui/admin/`.

---

## 7. Useful Diagnostic Commands

```bash
# Full server config, DB, masterdata, and offline CDN report
./target/release/idolfestive --check --json-report

# Inspect live offline readiness over HTTP
curl -s http://127.0.0.1:8080/api/offline-readiness

# Check running daemon status and recent logs
./target/release/idolfestive --daemon-status --json-report
./target/release/idolfestive --daemon-logs

# Audit a patched or stock SIFAS APK
./target/release/idolfestive --audit-apk path/to/llas.apk

# Verify Android build toolchain (Rust targets, NDK, SDK, Gradle)
python3 scripts/idolfestive_build.py doctor

# Verify active USB tunnels
adb reverse --list
```
