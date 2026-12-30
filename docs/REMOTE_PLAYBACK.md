# Multi-Device Setup & Remote Playback Guide

Retrono separates **library management, decoding, and DSP** from **user interfaces** and **audio outputs** so you can run each piece on the hardware that makes the most sense for your listening room.

---

## 1. Roles & Binaries

**"Core"** is the engine role (SQLite library, folder watcher, decoders, 64-bit DSP, queue, and multi-room sync). Three binaries deploy those roles across devices:

| Binary | Role | What runs on this device |
| :--- | :--- | :--- |
| **`retrono`** | All-in-one desktop *(default)*<br>or **Remote UI** (`--remote`) | **Default:** GPUI interface + embedded Core (local DB, scanner, DSP, and network listeners).<br>**With `--remote <ip>:9400`:** GPUI interface only — no local DB or scanner; controls a remote Core over TCP. |
| **`retrono-server`** | Dedicated Headless Core | Always-on daemon (NAS, mini PC, Linux server) with no GUI. Indexes folders, runs DSP, manages zones, and streams audio to endpoints. |
| **`retrono-bridge`** | Network Audio Endpoint (Output) | Lightweight receiver (`~8 MB` RAM) for a device plugged into a DAC/amp (Raspberry Pi, living-room mini PC, second desktop). Advertises over mDNS and outputs directly to that device's WASAPI/ASIO, CoreAudio, or ALSA/PipeWire hardware. |

> **Core vs. Server:** Both `retrono` (default mode) and `retrono-server` run the exact same Core engine (`retrono-server` crate). The only difference is whether the desktop GUI is attached.

```text
              ┌──────────────────────────────────────────────────┐
              │   Device A: Core (retrono-server OR retrono)     │
              │   • Music storage + SQLite library + FTS5        │
              │   • Decoding + 64-bit DSP + Queue & Zone sync    │
              │   • ORAT :9400 | SlimProto :3483/:9000 | WS :9402│
              └────────────┬────────────────────────┬────────────┘
                           │                        │
        TCP postcard RPC   │                        │  mDNS discovery +
        (:9400)            │                        │  ORAT TCP :9410 / UDP :9411
                           ▼                        ▼
        ┌──────────────────────────┐   ┌────────────────────────────────────┐
        │ Device B: Remote UI      │   │ Device C & D: Audio Endpoints      │
        │ retrono --remote A:9400  │   │ • retrono-bridge (DAC / Speakers)  │
        │ (Browse & control only)  │   │ • Squeezelite / WiiM (SlimProto)   │
        └──────────────────────────┘   └────────────────────────────────────┘
```

---

## 2. Scenario 1: Laptop Local Music → Raspberry Pi DAC & Speakers

Play files stored on your laptop directly through a Raspberry Pi connected to your DAC and speakers.

1. **On the Laptop (source & controller):**
   Run **`retrono`** normally (embedded Core + UI). Add your local music folders in **Home** or **Settings → Storage**.
2. **On the Raspberry Pi (output endpoint):**
   Run **`retrono-bridge`** instead of the full desktop app:
   ```bash
   retrono-bridge --name "Pi DAC"
   ```
   *(Running the full `retrono` app on the Pi starts its own separate Core rather than exposing the Pi as a remote output for your laptop.)*
3. **Select the Pi zone on the Laptop:**
   - The Pi announces itself automatically over **mDNS** on the local network.
   - Click the **Zone** button (bottom-right of the playbar) to open **Audio Output Zone** and select **"Pi DAC"**.
   - If the Pi does not appear immediately, open **Settings → Network, Multi-Room & Extensions** and click **Refresh Endpoints**.
4. **Hit Play:**
   Your laptop reads your local files, decodes PCM/DSD (and applies any active 64-bit DSP), and streams bit-perfect audio over **ORAT** to the Pi's DAC.

---

## 3. Scenario 2: Always-On Headless Server / NAS + Multiple Controllers

Keep your library online 24/7 on a server or NAS, control it from any laptop/desktop, and play to multiple rooms.

1. **On the Server / NAS (`192.168.1.50`):**
   ```bash
   retrono-server --name "Home Core" --data-dir /srv/retrono
   ```
2. **On each Audio Endpoint (living room, desk, bedroom):**
   ```bash
   retrono-bridge --name "Living Room DAC" --clock-priority 80
   retrono-bridge --name "Desk DAC" --clock-priority 50
   ```
3. **On any Laptop / Desktop Controller:**
   ```bash
   retrono --remote 192.168.1.50:9400
   ```
   The remote UI connects directly to the server's library, queue, DSP, and zone picker with no local database required.

---

## 4. Scenario 3: SlimProto Endpoints (Squeezelite, WiiM, etc.)

Every Retrono Core (`retrono` and `retrono-server`) includes a built-in **SlimProto** server (`TCP :3483` control, `TCP :9000` HTTP audio stream). Devices already running **Squeezelite** or compatible SlimProto receivers can connect directly to your Core without running `retrono-bridge`.

Toggle SlimProto on or off in **Settings → Network, Multi-Room & Extensions**.

---

## 5. Multi-Room Grouping, Clock Sync & Zone Transfer

- **ORAT Transport:** Control, metadata, and clock synchronization run over TCP (`:9410` default per bridge). Audio streams over UDP (`:9411` default) with an 80 ms jitter buffer and NACK packet retransmission for glitch-free playback.
- **Zone Grouping:** Open **Audio Output Zone** and click **Group** next to another zone. The device with the highest `--clock-priority` acts as the master clock, and followers continuously micro-adjust drift (`< 1 ms` skew).
- **Zone Transfer:** Click **Transfer** next to another zone to hand off the current track, exact playback position, and queue cleanly.
- **WebSocket JSON-RPC API:** External scripts and home-automation tools can connect to `ws://<core-ip>:9402` to subscribe to state updates and control playback.

---

## 6. CLI Reference

### `retrono` (Desktop App / Remote UI)
| Flag | Default | Description |
| :--- | :--- | :--- |
| `--remote <host:port>` | *(embedded)* | Connect UI to a remote Core (e.g. `192.168.1.50:9400`). |
| `--data-dir <path>` | OS data dir | Override the local database, artwork cache, and config directory. |
| `--portable` | off | Keep all data strictly inside `<exe_dir>/data` with zero external writes. |

### `retrono-server` (Headless Core Daemon)
| Flag | Default | Description |
| :--- | :--- | :--- |
| `--name <name>` | `Retrono Core` | Friendly Core name advertised on the network. |
| `--data-dir <path>` | OS data dir | Override database, artwork cache, and config directory. |
| `--portable` | off | Keep all data strictly inside `<exe_dir>/data`. |
| `--bind <ip>` | `0.0.0.0` | Interface IP to bind listeners on. |
| `--orat-port <port>` | `9400` | ORAT remote control RPC port. |
| `--slimproto-port <port>` | `3483` | SlimProto control port. |
| `--slimproto-http-port <port>` | `9000` | SlimProto HTTP audio streaming port. |
| `--ws-port <port>` | `9402` | WebSocket JSON-RPC extension API port. |
| `--no-mdns` | off | Disable mDNS service advertisement and discovery. |

### `retrono-bridge` (Headless Audio Endpoint)
| Flag | Default | Description |
| :--- | :--- | :--- |
| `--name <name>` | `Retrono Bridge` | Friendly zone name shown in **Audio Output Zone**. |
| `--id <id>` | slug of `--name` | Stable unique endpoint identifier. |
| `--bind <ip>` | `0.0.0.0` | Interface IP to bind endpoint listeners on. |
| `--port <port>` | `9410` | ORAT endpoint TCP control port. |
| `--audio-port <port>` | `9411` | ORAT endpoint UDP audio port. |
| `--clock-priority <0-255>` | `50` | Group sync clock election priority (higher wins). |
| `-d, --device <id>` | *(auto)* | Target a specific output device id (e.g. `hw:1,0` or `plughw:1,0`). |
| `--mode <exclusive\|shared>` | `exclusive` | Default output mode when a client does not override it. |
| `-l, --list-devices` | — | List available output devices on this machine and exit. |
| `--no-mdns` | off | Disable mDNS advertisement. |
| `-h, --help` | — | Show CLI usage and exit. |

---

## 7. Network Ports & Firewall Rules

If a firewall is active between devices on your LAN, allow the following ports:

| Host | Protocol & Port | Purpose |
| :--- | :--- | :--- |
| Core (`retrono` / `retrono-server`) | `TCP 9400` | ORAT remote UI / Core control RPC |
| Core (`retrono` / `retrono-server`) | `TCP 3483` | SlimProto player control |
| Core (`retrono` / `retrono-server`) | `TCP 9000` | SlimProto HTTP audio stream |
| Core (`retrono` / `retrono-server`) | `TCP 9402` | WebSocket JSON-RPC Extension API |
| Bridge (`retrono-bridge`) | `TCP 9410` | ORAT endpoint control & clock sync |
| Bridge (`retrono-bridge`) | `UDP 9411` | ORAT audio packets & NACK recovery |
| All devices | `UDP 5353` | mDNS automatic LAN discovery |

---

## 8. Raspberry Pi & Linux Notes

### Installing Prebuilt ARM64 (`aarch64`) Packages
Releases (v0.1.2-alpha and later; latest v0.1.6-alpha) include native Linux ARM64 headless packages (`retrono-bridge` and `retrono-server`, verified with checksums in `SHA256SUMS.txt`):

**Option A — Debian / Raspberry Pi OS (`.deb`, includes `systemd` units):**
```bash
sudo apt-get install ./retrono-headless_<version>_arm64.deb

# Auto-start the audio bridge on boot:
sudo systemctl enable --now retrono-bridge

# Or run the headless Core server instead:
sudo systemctl enable --now retrono-server
```

**Option B — Standalone `.tar.gz` archives:**
```bash
tar -xzf retrono-bridge-<version>-linux-arm64.tar.gz
sudo install -m755 retrono-bridge-<version>-linux-arm64/retrono-bridge /usr/local/bin/
sudo install -m644 retrono-bridge-<version>-linux-arm64/retrono-bridge.service /etc/systemd/system/
# Edit ExecStart in /etc/systemd/system/retrono-bridge.service if using /usr/local/bin or --device
sudo systemctl daemon-reload
sudo systemctl enable --now retrono-bridge
```

### Building `retrono-bridge` from Source (Optional Fallback)
`retrono-bridge` compiles cleanly on a 64-bit Raspberry Pi without any GUI or Vulkan dependencies:

```bash
sudo apt-get update
sudo apt-get install -y build-essential libasound2-dev pkg-config

git clone https://github.com/chiay/retrono.git
cd retrono
cargo build --release -p retrono-bridge

# Binary output:
./target/release/retrono-bridge --name "Pi DAC"
```

### Selecting a USB DAC in ALSA
List all detected ALSA playback hardware devices (`hw:<card>,<dev>`) and `default`:

```bash
retrono-bridge --list-devices
```

Then start the bridge pointing directly at your USB DAC (e.g. `hw:1,0`):

```bash
retrono-bridge --name "Pi DAC" --device hw:1,0
```

When opening an ALSA `hw:` device fails (for example, format mismatch or missing card), Retrono automatically falls back in order: `hw:<card>,<dev>` → `plughw:<card>,<dev>` → `default`. You can also switch between the bridge's advertised outputs remotely from the Core's **Audio Output Zone** picker.

### Auto-Starting `retrono-bridge` with `systemd`
Save the following unit to `/etc/systemd/system/retrono-bridge.service` (adjust `User` and `ExecStart` path):

```ini
[Unit]
Description=Retrono Bridge Audio Endpoint
After=network-online.target sound.target
Wants=network-online.target

[Service]
Type=simple
User=pi
SupplementaryGroups=audio
ExecStart=/usr/local/bin/retrono-bridge --name "Pi DAC"
Restart=on-failure
RestartSec=3

[Install]
WantedBy=multi-user.target
```

Enable and start it:

```bash
sudo cp target/release/retrono-bridge /usr/local/bin/
sudo systemctl daemon-reload
sudo systemctl enable --now retrono-bridge
```
