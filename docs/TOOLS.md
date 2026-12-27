# Retrono — Optional Build Features & Third-Party Audio Tools

Reference for **optional Cargo build features** and **third-party audio/verification tools** used alongside Retrono.

> For core platform toolchains (Rust `1.101.0`, MSVC / Xcode CLT / Linux dev packages), CI dependencies, and packaging tools (`WiX`, `NSIS`, `create-dmg`, `cargo-deb`, `flatpak-builder`, `appimagetool`), see [docs/DEV_TOOLS.md](DEV_TOOLS.md).

---

## 1. Optional Cargo Build Features

Default release builds are pure Rust (plus standard OS audio/windowing libraries) and enable only royalty-free codecs. Enable the features below explicitly when needed:

| Feature Flag | Crate(s) | Purpose | Notes |
| :--- | :--- | :--- | :--- |
| `--features aac` | `retrono`, `retrono-server-app`, `retrono-audio` | Enables `symphonia/aac` decoding (`.m4a` / `.aac`). | Disabled by default in pre-built releases due to AAC patent pools. |
| `--features ffmpeg` | `retrono-audio` | Feature gate for `ffmpeg-next` fallback decoding (`WavPack`, `APE`, `SACD ISO`, HLS). | Requires FFmpeg dev libraries (see [DEV_TOOLS.md](DEV_TOOLS.md)). |
| `--features pipewire` | `retrono-audio` | Feature gate for the Linux PipeWire output backend. | Linux only; requires `libpipewire-0.3-dev`. |
| `--features airplay` | `retrono-transport` | Enables the optional AirPlay 2 (RAOP) output plugin. | Opt-in transport driver. |
| `--features chromecast` | `retrono-transport` | Enables the optional Chromecast output plugin. | Opt-in transport driver. |
| `--features upnp` | `retrono-transport` | Enables the optional OpenHome/UPnP/DLNA output plugin. | Opt-in transport driver. |

### Example Build & Test Commands

```bash
# Build desktop app with opt-in AAC decoding
cargo build --release -p retrono --features aac

# Build headless Core server with opt-in AAC decoding
cargo build --release -p retrono-server-app --features aac

# Test audio engine with AAC decoding enabled
cargo test -p retrono-audio --features aac

# Test transport crate with all optional network output plugins
cargo test -p retrono-transport --all-features
```

---

## 2. Third-Party Audio & Verification Tools

All tools below are optional at runtime or strictly for local testing and verification.

### 2.1 FlexASIO (Windows ASIO Virtual Driver for Testing)

Retrono uses the pure-Rust, MIT-licensed **`azo`** crate to communicate directly with Windows ASIO drivers over COM — **no Steinberg ASIO SDK download, `CPAL_ASIO_DIR`, or `--features asio` build flag is required.** At runtime on Windows, install your DAC manufacturer's ASIO driver. If you lack dedicated ASIO hardware, **FlexASIO** provides a convenient virtual driver for local testing.

**Install:**
- Download the latest installer from the `dechamps/FlexASIO` GitHub releases page (or check `winget search FlexASIO`).

**Verify:**
- Launch Retrono on Windows and open **Audio Output Zone** — `FlexASIO` should appear with the **`ASIO`** badge.

**Uninstall:**
- Remove via Windows **Settings → Apps → Installed apps** (or `winget uninstall FlexASIO`).

---

### 2.2 Squeezelite (SlimProto Endpoint Verification)

Used to test Retrono's built-in SlimProto server (`TCP :3483` control / `TCP :9000` HTTP audio stream) locally without dedicated streamer hardware.

**Install:**
- **Windows:** Download the latest release zip from the `ralph-irving/squeezelite` GitHub releases page and extract to a folder (e.g., `C:\tools\squeezelite`).
- **macOS:**
  ```bash
  brew install squeezelite
  ```
- **Linux (Debian / Ubuntu):**
  ```bash
  sudo apt-get install -y squeezelite
  ```

**Verify:**
```bash
squeezelite -?
```

**Uninstall:**
- **Windows:** Delete the extracted folder (e.g., `Remove-Item -Recurse -Force C:\tools\squeezelite`).
- **macOS:**
  ```bash
  brew uninstall squeezelite
  ```
- **Linux (Debian / Ubuntu):**
  ```bash
  sudo apt-get remove --purge -y squeezelite && sudo apt-get autoremove -y
  ```

---

### 2.3 FFmpeg CLI (LUFS / True Peak Reference & Test Fixtures)

Used to cross-check `ebur128` loudness and True Peak measurements (`±0.1 dB` accuracy gate) and generate synthetic audio test fixtures.

**Install:**
- **Windows (PowerShell):**
  ```powershell
  winget install -e --id Gyan.FFmpeg
  ```
- **macOS:**
  ```bash
  brew install ffmpeg
  ```
- **Linux (Debian / Ubuntu):**
  ```bash
  sudo apt-get install -y ffmpeg
  ```

**Verify:**
```bash
ffmpeg -version
```

**Uninstall:**
- **Windows (PowerShell):**
  ```powershell
  winget uninstall -e --id Gyan.FFmpeg
  ```
- **macOS:**
  ```bash
  brew uninstall ffmpeg
  ```
- **Linux (Debian / Ubuntu):**
  ```bash
  sudo apt-get remove --purge -y ffmpeg && sudo apt-get autoremove -y
  ```

---

### 2.4 `cargo-deny` (Third-Party License Auditing)

Used by CI's `hygiene` job against [deny.toml](../deny.toml) to enforce permissive + `MPL-2.0` dependency rules and block GPL/AGPL-only crates.

**Install:**
```bash
cargo install cargo-deny --locked
```

**Verify:**
```bash
cargo deny --version
cargo deny check licenses
```

**Uninstall:**
```bash
cargo uninstall cargo-deny
```
