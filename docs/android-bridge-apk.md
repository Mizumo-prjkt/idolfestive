# Modular Rust Android Bridge `.so` & Slim LLAS APK Patching

This project completely replaces the legacy Go/C++ embedded APK runtime (`31.65 MiB` Go `libIdolFestive.so`, `4.92 MiB` C++ `libUnpackIdolFestive.so`, and `348 MiB` `assets/idolfestive.zip` + `assets/version.txt`) with two modular Rust libraries:

- **`crates/idolfestive-bridge` -> `libIdolFestive.so`**: Tiny loopback HTTP router/interceptor (`127.0.0.1:18088`) driven by `idolfestive_bridge.json`.
- **`crates/idolfestive-unpack` -> `libUnpackIdolFestive.so`**: Tiny no-op config seeder using `AAssetManager` (zero zip unpacking).

The game APK shrinks from **~`445 MiB` down to ~`60 MiB`**, keeps zero databases inside the game process, and never needs re-patching when you switch between Termux, a LAN PC, or a remote server.

---

## 1. Key Bridge Features

1. **First-responder live race:** When multiple server URLs are configured, the bridge probes all enabled URLs concurrently on startup (and during failover) and immediately connects to whichever healthy server answers first.
2. **Android Toast notifications:** On connection or mid-session failover, the bridge calls `UnityPlayer.idolfestiveAlert(String)` (UI-thread Android Toast) so you immediately see which server you connected to (for example: `IdolFestive Bridge: Connected to Termux / Local Server (http://127.0.0.1:8080, 2ms)`).
3. **Native in-game "Server Connection Lost" popup:** If every configured server is unreachable, the bridge returns SIFAS's unsigned `HTTP 403` Caution JSON (`caution_type: 20`) so the game displays a clear native popup explaining which servers were tried and how to recover instead of hanging on an opaque error code.
4. **Live Browser Switcher (`http://127.0.0.1:18088/_bridge/`):** Open this URL on your phone while the game is running to probe latencies, pin a server, add/remove links, or switch back to Auto-Select Fastest. Changes save into the app's own writable directory with no Android 11+ scoped-storage permission hacks.
5. **Local telemetry blocking:** Leftover analytics/telemetry requests routed through the bridge receive a clean local `200 OK` without leaving the device.

---

## 2. Building the ARM64 Android `.so` Libraries

Prerequisites:
- `rustup target add aarch64-linux-android`
- Android NDK installed (auto-detected from `ANDROID_NDK_HOME`, `/opt/android-ndk`, `/opt/android-sdk/ndk/*`, or `~/.android-sdk/ndk/*`)

Build both stripped release `.so` libraries (or everything including the Termux `.deb` in CI):

```bash
python3 scripts/idolfestive_build.py bridge
# Or build bridge .so + Termux aarch64 .deb in one command:
python3 scripts/idolfestive_build.py all
```

(`scripts/build-android-bridge.sh` remains as a thin wrapper around `scripts/idolfestive_build.py bridge`.)

This compiles `idolfestive-bridge` and `idolfestive-unpack` for `aarch64-linux-android`, writes them to:
- `android/arm64-v8a/libIdolFestive.so`
- `android/arm64-v8a/libUnpackIdolFestive.so`

and prints their exported JNI symbols (`JNI_OnLoad`, `JNI_OnUnload`, `Java_com_unity3d_player_UnityPlayer_unpackIdolFestive`).

---

## 3. Generating Your Own Private RSA Keypair

Before patching your APK, generate a user-owned RSA-1024 keypair so you do not share the public reference key:

- **Desktop GUI:** Open **APK Patcher** -> click **Generate Own Private Keypair**.
- **CLI / Termux:** Run `idolfestive --generate-keys` (backs up any existing `.pem` files and writes `privatekey.pem` with mode `0600`).

Copy your `privatekey.pem` and `publickey.pem` to every `idolfestive` host you plan to connect to (PC, Termux, VPS) so one patched APK logs into all of them seamlessly.

---

## 4. Patching Your JP or EN LLAS APK

1. Open the Desktop GUI -> **APK Patcher**.
2. Confirm the toolchain strip shows `libIdolFestive.so OK` and `libUnpackIdolFestive.so OK`.
3. Select your source APK and output APK path.
4. Enable **Rust bridge `.so` interceptor** (automatically strips legacy `assets/idolfestive.zip` + `assets/version.txt` and embeds your compiled Rust `.so` files uncompressed for `zipalign -p 4`).
5. In **Target server URL(s)**, enter one or more comma-separated URLs, for example:
   `http://192.168.1.50:8080, http://127.0.0.1:8080`
6. Keep **Embed server publickey.pem** and **Offline telemetry redirection** enabled, then click **Patch & Sign APK**.

---

## 5. `idolfestive_bridge.json` Schema Reference

The patcher bundles your initial config as `assets/idolfestive_bridge.json`, which `libUnpackIdolFestive.so` seeds into app storage on first launch without overwriting later edits:

```json
{
  "listen_addr": "127.0.0.1:18088",
  "endpoints": [
    {
      "id": "srv_1",
      "name": "LAN PC",
      "url": "http://192.168.1.50:8080",
      "cdn_url": null,
      "enabled": true
    },
    {
      "id": "srv_2",
      "name": "Termux / Local Server",
      "url": "http://127.0.0.1:8080",
      "cdn_url": null,
      "enabled": true
    }
  ],
  "pinned_endpoint_id": null,
  "probe_timeout_ms": 1500,
  "request_timeout_ms": 15000,
  "block_telemetry": true,
  "show_toast_notifications": true,
  "disconnect_title": "Server Connection Lost"
}
```
