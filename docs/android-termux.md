# Running IdolFestive on Android with Termux + Termux:API

Running `idolfestive` inside **Termux** lets you keep a full, self-contained SIFAS server on your phone with zero `systemd` requirement and without relying on an unverified standalone server APK.

> **Store signature warning:** Install **Termux** and **Termux:API** from the **same distribution source** (both Google Play Store, or both F-Droid/GitHub). Android rejects the `Termux:API` permission bridge if the two apps are signed by different keys.

---

## 1. Prerequisites in Termux

Open Termux and install the runtime packages:

```bash
pkg update && pkg upgrade -y
pkg install -y termux-api sqlite openssl git rust
```

Grant Termux storage permission if you plan to keep large offline `.tar` asset archives in shared storage:

```bash
termux-setup-storage
```

Disable Android battery optimization for **Termux** in Android Settings (`Apps -> Termux -> Battery -> Unrestricted`) so Android does not suspend the server mid-live.

---

## 2. Install `idolfestive` in Termux

### Option A: Install via Community APT Repository (`termux-apt-repo` on GitHub Pages)

Once published with `scripts/idolfestive_build.py termux-repo --sign`, Android users can install and update `idolfestive` + `idolfestive-termux` in two commands without compiling Rust on their phone:

```bash
curl -fsSL https://<user>.github.io/<repo>/idolfestive.gpg \
  -o "$PREFIX/etc/apt/trusted.gpg.d/idolfestive.gpg"
echo "deb https://<user>.github.io/<repo> stable main" \
  > "$PREFIX/etc/apt/sources.list.d/idolfestive.list"
pkg update && pkg install idolfestive
```

### Option B: Build the Termux `.deb` & APT Repo from Linux / CI

Use our stdlib-only Python build tool (`scripts/idolfestive_build.py`):

```bash
# Inspect host NDK, Rust targets, and packaging tools
python3 scripts/idolfestive_build.py doctor

# Cross-compile idolfestive (bundled SQLite + rustls, Bionic-only) and build .deb
python3 scripts/idolfestive_build.py termux-deb

# Generate a GPG-signed GitHub Pages APT repository (requires: pip3 install termux-apt-repo)
python3 scripts/idolfestive_build.py termux-repo --sign --gpg-key <your-gpg-key-id>
```

You can also install the `.deb` directly on a phone via `pkg install ./idolfestive_0.1.0_aarch64.deb`.

### Option C: Build directly on-device inside Termux

```bash
cd ~
git clone <your-idolfestive-repo> idolfestive
cd idolfestive
cargo build --release -p idolfestive-server
cp target/release/idolfestive ~/idolfestive-workspace/idolfestive
```

### Copy your workspace data + user-owned RSA keys from PC

Never keep the public reference `privatekey.pem` if you want private ownership of your server handshake. Generate your own RSA keypair once on PC or inside Termux:

```bash
./scripts/termux-idolfestive.sh generate-keys --workspace ~/idolfestive-workspace
```

Then ensure the exact same `privatekey.pem` and `publickey.pem` exist in both your PC workspace and `~/idolfestive-workspace/` on Termux. Patch your LLAS APK once with `Embed server publickey.pem` enabled so the same APK works seamlessly with both PC and Termux.

Copy your workspace data into `~/idolfestive-workspace/`:
- `privatekey.pem` (mode `0600`) and `publickey.pem`
- `assets/` (`db/`, `stages/`, `init/`) and `static/`
- Optional offline CDN archive (`sifas-*-cdn-assets-*.tar`)
- Optional existing `userdata.db` and `config.json`

Configure Web Admin credentials once (CLI master control):

```bash
~/idolfestive-workspace/idolfestive --workspace-root ~/idolfestive-workspace --set-webadmin-password
```

---

## 3. Start & Manage the Server with `Termux:API`

Use the included launcher script (`scripts/termux-idolfestive.sh`):

```bash
chmod +x scripts/termux-idolfestive.sh
./scripts/termux-idolfestive.sh start --workspace ~/idolfestive-workspace --region en --bind 127.0.0.1:8080
```

What the launcher does automatically:
1. Acquires a Termux wake lock (`termux-wake-lock`) so Android Doze does not pause HTTP responses while the game is in the foreground.
2. Runs `idolfestive` in foreground mode (Termux environment is automatically detected by `idolfestive-core`).
3. Posts a persistent Android notification (`Termux:API`) with two one-tap action buttons:
   - **Web Admin**: opens `http://127.0.0.1:8080/webui/admin/` in your phone browser.
   - **Stop Server**: sends a graceful authenticated shutdown via `--daemon-stop` and releases the wake lock.

Useful maintenance commands:

```bash
./scripts/termux-idolfestive.sh status --workspace ~/idolfestive-workspace
./scripts/termux-idolfestive.sh logs   --workspace ~/idolfestive-workspace
./scripts/termux-idolfestive.sh stop   --workspace ~/idolfestive-workspace
```

---

## 4. Connecting Your LLAS APK to Termux

- **With the Rust Bridge `.so` (recommended):** Add `http://127.0.0.1:8080` alongside your LAN PC IP in `idolfestive_bridge.json` (or via `http://127.0.0.1:18088/_bridge/`). When you are away from home, the bridge automatically races your links, picks Termux `127.0.0.1:8080` as the fastest responder, and shows a Toast confirming the connection.
- **Direct mode (no `.so`):** Patch your APK directly to `http://127.0.0.1:8080` with your own `publickey.pem` embedded.
