# Full Offline & USB Independence Guide

This guide explains how to run `idolfestive` and an Android SIFAS client completely offline over a USB cable with zero external internet dependency and zero redundant 22+ GB disk extraction.

## How Local Asset Delivery Works

When `cdn_server` points to an external internet mirror and Wi-Fi is disabled on the phone:
- `POST /login/startup`, `POST /login/login`, and `POST /asset/getPackUrl` succeed over USB (`adb reverse tcp:8080 tcp:8080`), creating a UID.
- Asset downloads then stall because the client tries to fetch metapacks from the external HTTPS domain instead of `localhost:8080`.

`idolfestive` solves this with `LocalCdnStore` (`crates/idolfestive-clientdb/src/local_cdn.rs`):
1. On startup, `idolfestive` reads any uncompressed `sifas-*-cdn-assets-*.tar` archive configured in `local_cdn_path` (or inside your workspace `static/` directory) or unpacked `meta*/` directories.
2. It seeks across the 512-byte POSIX/USTAR headers without extracting the 22 GB archive, building a `metapack_name -> byte_offset` index in under a second with minimal RAM.
3. `/static/{*path}`, `/static_map/{file_name}`, `/static_api`, and `/static_virtual/{file_name}` read whole metapacks and byte-range slices directly out of the local `.tar` file.

## Step-by-Step Setup for 100% Offline USB Play

### 1. Place or Verify Local Data
Confirm these local paths exist (either directly in the workspace root or configured under `paths` in `config.json`):
- Masterdata & manifests: `assets/db/gl/` (and/or `assets/db/jp/`)
- Encrypted static DBs: `static/<master_version>/`
- RSA keypair: `privatekey.pem` and `publickey.pem`
- Local 22 GB CDN archive: set `local_cdn_path` in `config.json` (or place `sifas-*-cdn-assets-*.tar` inside `static/`)

### 2. Switch `config.json` to Local Offline CDN Mode
Either click **Enable Offline Local CDN** in the GPUI **Overview** panel, or edit `config.json`:

```json
{
  "server_address": "0.0.0.0:8080",
  "cdn_server": "idolfestive",
  "cdn_partial_file_capability": "mapped_file",
  "local_cdn_path": "",
  "region_init_mode": "en",
  "adb": {
    "auto_reverse_on_start": true,
    "device_port": 8080,
    "host_port": 8080
  }
}
```

With `cdn_server = "idolfestive"` and `cdn_partial_file_capability = "mapped_file"`, `/asset/getPackUrl` returns only `http://localhost:8080/static/<pack>` and `http://localhost:8080/static_map/<pack>`.

### 3. Patch APK Endpoint (If Not Already `http://localhost:8080`)
Open **APK Patcher** (`Ctrl+8`) in `idolfestive-gui`:
- Inspect your APK to confirm the endpoint URL is `http://localhost:8080` and the embedded `<RSAKeyValue>` matches your server `publickey.pem`.
- If converting an embedded Go-server APK (`LLAS_GL_EMBEDDED.apk`) into a lean USB client, enable **Strip `assets/idolfestive.zip`**, patch, sign, and install via ADB.

### 4. Establish the USB Tunnel
In `idolfestive-gui` under **ADB & Devices** (`Ctrl+4`), or from a terminal:

```bash
adb reverse tcp:8080 tcp:8080
adb reverse --list
```

Enabling **Auto-reverse on server start** applies this automatically whenever you click **Start server** in Overview.

### 5. Verify Full Independence Status
Check readiness in any of three ways:
- **CLI**: `cargo run --bin idolfestive -- --check --data-mode auto --region-mode en --json-report` (inspect `offline_readiness.fully_independent` and `matched_metapacks / total_metapacks`).
- **Live HTTP API**: `GET http://127.0.0.1:8080/api/offline-readiness`.
- **GPUI Desktop Panel**: Open **Overview** (`Ctrl+1`) and inspect the **Offline & USB independence check** box. Click **Index asset DBs** to also verify exact metapack coverage percentage against `asset_*.db`.

## Note on Android Wi-Fi-Off `NetworkReachability`
Even when `adb reverse` and `LocalCdnStore` serve 100% of API and asset requests locally over USB:
- Background `FirebaseInstanceId` logcat errors (`SERVICE_NOT_AVAILABLE`) are harmless when offline.
- Unity's `Application.internetReachability` queries Android `ConnectivityManager.getActiveNetworkInfo()`. If both Wi-Fi and mobile data are completely disabled, Android reports `NotReachable`, which can cause Unity's bulk download prompt to complain about no network before opening a socket.
- If the game refuses to start a download batch while airplane mode / Wi-Fi-off is active, either keep Wi-Fi connected to an offline local router or enable USB tethering so Android reports an active network interface while all game traffic still stays 100% on USB `localhost:8080`.
