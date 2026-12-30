<div align="center">

<img src="docs/assets/retrono-banner.png" alt="Retrono — Open-Source Audiophile Music Player & Library" width="100%" />

<br />

<p>
  <strong>An open-source, local-first audiophile music player and entity-graph media library built with Rust and GPUI.</strong><br />
  Zero sign-in · Zero subscription · Zero telemetry · Runs natively on Windows, macOS, and Linux.
</p>

<p>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-Apache--2.0-7C6CF6?style=for-the-badge" alt="License: Apache-2.0" /></a>
  <a href="rust-toolchain.toml"><img src="https://img.shields.io/badge/Rust-1.101%2B-orange?style=for-the-badge&logo=rust&logoColor=white" alt="Rust 1.101+" /></a>
  <img src="https://img.shields.io/badge/UI-GPUI%20%7C%20120%20FPS-B36BFF?style=for-the-badge" alt="GPUI 120 FPS" />
  <img src="https://img.shields.io/badge/Platforms-Windows%20%7C%20macOS%20%7C%20Linux-4DA3FF?style=for-the-badge" alt="Windows, macOS, Linux" />
  <img src="https://img.shields.io/badge/Audio-WASAPI%20%7C%20ASIO%20%7C%20CoreAudio%20%7C%20ALSA-3DDC84?style=for-the-badge" alt="Direct OS Audio Backends" />
  <img src="https://img.shields.io/badge/Privacy-Offline--First%20%7C%20Zero%20Telemetry-1F2230?style=for-the-badge" alt="Offline-First & Zero Telemetry" />
</p>

<p>
  <a href="#why-retrono">Why Retrono?</a> ·
  <a href="#signal-path">Signal Path</a> ·
  <a href="#features">Features</a> ·
  <a href="#system--device-requirements">Requirements</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#roadmap">Roadmap</a> ·
  <a href="#quick-start">Quick Start</a> ·
  <a href="#documentation">Documentation</a>
</p>

</div>

---

## Why Retrono?

Most audiophile music players force you to choose between **reference-grade playback & rich library intelligence** (locked behind expensive subscriptions, cloud accounts, and closed ecosystems) or **simple folder players** that lack transparent signal paths, serious DSP, and classical-aware metadata modeling.

**Retrono** bridges that gap as a free, open-source, native Rust desktop application:

- **No accounts, no cloud lock-in, no tracking** — launch immediately into your local library.
- **Bit-perfect hardware output** — direct exclusive OS backends (including first-class pure-Rust COM Windows **ASIO** with Native DSD/DoP).
- **Studio-grade 64-bit `f64` DSP** — optional per-zone processing with OPRA headphone EQ, convolution, sample rate conversion, and live clipping/speed telemetry.
- **Instant, scalable entity-graph library** — embedded SQLite (`WAL` + `FTS5` + `sqlite-vec`) with hyperlinked credits, classical works & performances, and sub-15 ms faceted **Focus** filtering.
- **GPU-accelerated 120 FPS UI** — built on **GPUI** (`gpui-kit`) with custom `canvas` waveform seekbars and interactive logarithmic EQ curve editing.

---

## Signal Path

Every sample travelling from disk to DAC is tracked in real time. Open the **Signal Path** popover from the playbar to verify bit-exact delivery, active DSP stages, sample-rate conversions, **Processing Speed (`XX.Xx`)**, and clipping indicators.

<p align="center">
  <img src="docs/assets/signal-path.svg" alt="Retrono Bit-Perfect Signal Path Diagram" width="100%" />
</p>

| Tier | Color | Meaning |
| :--- | :--- | :--- |
| **Lossless** | `#B36BFF` Purple | Bit-perfect PCM or Native DSD / DoP v1.1 straight to exclusive hardware output. |
| **Enhanced** | `#3B9EFF` Blue | Active 64-bit `f64` DSP (Headroom, PEQ, OPRA, Convolution, Crossfeed, Volume Leveling, SRC). |
| **High Quality** | `#38C976` Green | OS shared mixer resampling or high-bitrate lossy streams (AAC / Ogg Vorbis / Opus). |
| **Low Quality** | `#F5B73B` Amber | Low-bitrate lossy playback or output clipping / attenuation warning. |

---

## Features

<table>
  <tr>
    <td width="50%" valign="top">

### Bit-Perfect Audio Engine
- **Direct OS Exclusive Backends** — Windows **WASAPI** (Exclusive & Shared) + pure-Rust COM **ASIO** (`azo`, zero Steinberg SDK dependency), macOS **CoreAudio** (Hog / Integer Mode), and Linux **ALSA** (`hw:`) / **PipeWire**.
- **Comprehensive Decoding** — `symphonia` (FLAC, ALAC, WAV, AIFF, MP3, Ogg Vorbis, PCM, ADPCM) + pure-Rust **DSF / DFF / DoP v1.1** parser. Patent-encumbered **AAC** decoding is disabled by default in pre-built releases and opt-in from source with `--features aac` (+ optional feature-gated `ffmpeg` fallback).
- **Native ASIO DSD & DoP** — Full PCM sample types (`I16`–`F64`), automatic sample-rate switching, Resync Delay (`0–5000 ms`), `kAsioResetRequest` recovery, and **Open ASIO Control Panel** integration.
- **Lock-Free Real-Time Pipeline** — `rtrb` SPSC ring buffer with zero callback locks/allocations and dual-decoder gapless playback.

  </td>
  <td width="50%" valign="top">

### 64-Bit Retrono DSP Suite & OPRA
- **Atomic-Swap Pipeline** — `arc-swap` live reconfiguration with smooth coefficient ramping and TPDF dither / noise shaping.
- **All 8 DSP Stages** — Headroom Management (+ live clip LED), Sample Rate Conversion (`rubato` FFT SRC + DSD↔PCM / SDM), Parametric EQ, **OPRA Headphone EQ**, Partitioned FFT Convolution (`realfft`, `.wav` / REW `.cfg` / `.zip`, true-stereo 4-ch), Speaker Setup, Crossfeed (BS2B / Chu Moy / Jan Meier / Custom), and Procedural EQ.
- **Interactive GPU EQ Canvas** — Real-time `20 Hz – 20 kHz` logarithmic magnitude curve with draggable filter nodes and click-free parameter updates.
- **OPRA Catalog Sync** — Searchable headphone profile database (`opra-project/OPRA` JSONL) with built-in starter profiles and one-click apply.

  </td>
  </tr>
  <tr>
    <td width="50%" valign="top">

### Entity-Graph Library, Classical & Focus
- **Fast Embedded Storage** — `rusqlite` (bundled) + `WAL` + `FTS5` + `sqlite-vec` with covering indexes and serialized batched writes.
- **Parallel Indexing & Live Watch** — `lofty` + Rayon scanner and `notify` filesystem watcher with multi-disc handling, album version grouping (`is_primary`), and tiered thumbnail caching.
- **Classical Works & Credits** — Multi-strategy Work/Movement parser, **Composers** & **Compositions (Works / Performances)** views, and hyperlinked **Credits** across albums, tracks, and artists.
- **Sub-15 ms Focus & Organization** — Faceted **Focus** filter bar (Include/Exclude toggles, AND/OR logic, codec/sample-rate/year/DR/label/composer facets), **Bookmarks**, **Tags**, and rule-based **Smart Playlists**.

  </td>
  <td width="50%" valign="top">

### Analysis, Waveforms & Discovery
- **Audio Analysis** — `ebur128` loudness (LUFS, True Peak, Dynamic Range `DR`, silence trimming), 2048-bin waveform envelopes, and pure-Rust 23D acoustic vectors (`rustfft`) stored in `sqlite-vec`.
- **Listening Ergonomics** — GPU `canvas` **Waveform Seekbar**, playbar **Shuffle / Repeat All / Repeat One** controls, sequential **Play Across Albums** (strict Albums view order, mutually exclusive with Shuffle and Local Radio), full **Queue** (reorder, history, crossfade, volume leveling), **Now Playing** stage, 10-foot **Display Mode**, **Profiles**, sleep timer, and OS media keys (`souvlaki` SMTC / MediaPlayer / MPRIS2).
- **Offline-First Enrichers** — Optional, SQLite-cached providers: **MusicBrainz**, **Cover Art Archive**, **Wikipedia/Wikidata**, **LRCLIB** (time-synced lyrics), **Radio Browser** (+ curated offline starter stations), **AcoustID** (`rusty-chromaprint`), and optional Discogs/Last.fm keys.
- **Hybrid Local Radio & Daily Mixes** — Combines `sqlite-vec` acoustic similarity with library graph affinity — works 100% offline.

  </td>
  </tr>
</table>

> **Status:** **v0.1.6-alpha** — All milestones (**M0–M7**) are complete, including upgrade-safe Windows Installer (`.msi`/`.exe`), single-folder Windows Portable (`.zip`), macOS Universal `.dmg`, Linux `x86_64` (`.deb`/`.AppImage`/Flatpak) and ARM64 (`aarch64` / Raspberry Pi) headless packages (`.deb` and `.tar.gz` for `retrono-bridge` & `retrono-server`), and automated cross-platform CI & Release workflows.

---

## System & Device Requirements

### Hardware & OS Baseline by Role

| Requirement | Desktop App (`retrono`) | Headless Core (`retrono-server`) | Audio Endpoint (`retrono-bridge`) |
| :--- | :--- | :--- | :--- |
| **OS & Architecture** | Windows 10 (1903+) / 11 `x64`; macOS 12.0+ Universal (`arm64` Apple Silicon & `x86_64` Intel); Linux `x64` (Ubuntu 22.04+, Debian 12+, Fedora, Arch) | Windows `x64`; macOS `arm64`/`x86_64`; Linux `x64` or `arm64` (`aarch64` — Raspberry Pi 3B+/4/5 64-bit OS, mini PCs, NAS) | Windows `x64`; macOS `arm64`/`x86_64`; Linux `x64` or `arm64` (`aarch64` — Raspberry Pi Zero 2 W / 3B+ / 4 / 5 64-bit OS, SBCs) |
| **CPU** | 64-bit dual-core min (4+ cores recommended for parallel scanning, analysis & heavy 64-bit DSP/SRC) | 64-bit dual-core min (4+ cores recommended for large libraries or multi-room DSP) | Any 64-bit CPU (single-core sufficient) |
| **RAM** | 2 GB min (4 GB+ recommended for 50k+ track libraries & convolution) | 512 MB min (1–2 GB+ recommended for large libraries) | 128 MB min (~8.2 MB RSS measured while streaming) |
| **GPU / Display** | Direct3D 11/12 (Windows), Metal (macOS), or Vulkan 1.1+ (Linux, X11/Wayland); min window `760×560`, `1280×800+` recommended | None required (headless) | None required (headless) |
| **Storage** | ~100 MB app + ~50–500 MB for SQLite library DB & artwork cache (SSD recommended) | ~20 MB binary + library DB & artwork cache | ~10 MB (`libc6` + `libasound2` on Linux) |

### Compatible Audio Hardware & Network Devices

- **Local DACs & Interfaces:** Class-compliant USB DACs (UAC1/UAC2), PCIe/Thunderbolt interfaces, headphone amps, and onboard audio via **WASAPI** / **ASIO** (Windows, including Native DSD/DoP), **CoreAudio** (macOS, including Hog & Integer mode), and **ALSA (`hw:`) / PipeWire** (Linux).
- **Single-Board Computers & Streamers:** 64-bit ARM Linux devices (Raspberry Pi Zero 2 W, Pi 3B+, Pi 4, Pi 5, and other `aarch64` Linux SBCs) via `retrono-bridge` (`.deb` / `.tar.gz` with systemd service) + USB or HAT DACs.
- **Network Players:** Any `retrono-bridge` ORAT endpoint, **SlimProto** players (**Squeezelite**, **WiiM**, Squeezebox hardware), and optional feature-gated AirPlay 2 / Chromecast / UPnP-DLNA receivers.
- **Network:** Local LAN (wired Ethernet recommended for 192 kHz+ PCM, DSD, or `< 1 ms` multi-room sync; 5 GHz Wi-Fi works for standard lossless playback).
- **Not Currently Supported:** 32-bit OS/CPUs (`x86`, `armv7`), iOS/Android mobile apps (Android local-to-remote streaming app planned in M8), and pre-Metal / pre-Vulkan GPUs for the desktop GUI (headless `retrono-server` and `retrono-bridge` run without a GPU).

---

## Architecture

Retrono is structured as a modular Cargo workspace with strict trait boundaries defined in `retrono-core` — keeping audio playback, DSP, storage, metadata enrichment, transport, and GPUI rendering cleanly decoupled for maintainability and performance.

<p align="center">
  <img src="docs/assets/architecture.svg" alt="Retrono Workspace Architecture Diagram" width="100%" />
</p>

| Crate / Binary | Role |
| :--- | :--- |
| `retrono-core` | Shared domain types, routes, `CoreCommand`/`CoreEvent`, and trait seams (`AudioDecoder`, `OutputBackend`, `DspStage`, `LibraryStore`, `MetadataProvider`, `NetworkTransport`). |
| `retrono-db` | Embedded SQLite (`WAL` + `FTS5` + `sqlite-vec`) schema, entity-graph/classical tables, Focus query engine, Smart Playlists, and hybrid Local Radio scoring. |
| `retrono-audio` | `symphonia` + pure-Rust DSF/DFF/DoP decoders, lock-free `rtrb` pipeline, gapless transitions, and OS exclusive backends (WASAPI, ASIO, CoreAudio, ALSA/PipeWire). |
| `retrono-dsp` | Atomic-swap (`arc-swap`) 64-bit `f64` DSP suite: Headroom, `rubato` SRC, PEQ, OPRA, `realfft` Convolution, Speaker Setup, Crossfeed, Procedural EQ, TPDF dither. |
| `retrono-library` | Parallel `lofty` scanner, `notify` live watcher, artwork cache, `ebur128` + 23D acoustic analyzer, and classical Work/Movement parser. |
| `retrono-metadata` | Optional, offline-cached enrichers: MusicBrainz, Cover Art Archive, Wikipedia, LRCLIB, Radio Browser, `rusty-chromaprint` AcoustID, Discogs/Last.fm. |
| `retrono-transport` | Network audio protocols: **ORAT** (mDNS, TCP `postcard` control, UDP NACK audio, `rubato` drift sync), built-in **SlimProto** server, multi-room `GroupOutputBackend`, and feature-gated AirPlay 2 / Chromecast / UPnP plugins. |
| `retrono-server` | Embedded/headless core runtime bridging async `tokio` services and the UI over `flume`, multi-zone manager, remote ORAT server, WebSocket JSON-RPC Extension API, and `souvlaki` OS media controls. |
| `retrono-ui` | GPUI desktop client (`gpui-kit`) with virtualized views, custom GPU `canvas` waveform & EQ editors, Signal Path popover, Zone Grouping/Transfer picker, and Dark/Light themes. |
| `apps/retrono` | Unified desktop application (`--remote <host:port>` for remote core, zero sign-in default local mode). |
| `apps/retrono-server` | Standalone headless core daemon (`retrono-server-app`). |
| `apps/retrono-bridge` | Lightweight ORAT network endpoint daemon (`retrono-bridge`, `~8.2 MB` RSS streaming). |

---

## Roadmap

| Milestone | Scope | Status | Issue |
| :--- | :--- | :---: | :---: |
| **M0: Foundation & CI** | Workspace (9 crates, 3 binaries), core trait seams, `gpui-kit` shell, Dark/Light themes, CI matrix. | Done | — |
| **M1: Bit-Perfect Playback & Signal Path** | `symphonia` + DSF/DFF/DoP decoders, lock-free `rtrb` pipeline, OS exclusive backends, 4-tier Signal Path UI. | Done | [#1](https://github.com/chiay/retrono/issues/1) |
| **M2: Library Engine & Core Browsing UI** | SQLite/FTS5/`sqlite-vec`, parallel `lofty` + `notify` scanner, artwork cache, virtualized views, instant search. | Done | [#2](https://github.com/chiay/retrono/issues/2) |
| **M3: Audio Analysis, Waveforms & Queue** | `ebur128` + 23D acoustic vectors, GPU waveform seekbar, Queue, Now Playing, Display Mode, Profiles, `souvlaki`. | Done | [#3](https://github.com/chiay/retrono/issues/3) |
| **M4: Retrono DSP Suite, OPRA & Windows ASIO** | 64-bit `f64` DSP (8 stages), GPU EQ canvas, OPRA sync, `realfft` convolution, `rubato` SRC, pure-Rust COM ASIO (PCM + Native DSD/DoP). | Done | [#4](https://github.com/chiay/retrono/issues/4) |
| **M5: Graph Metadata, Classical & Focus** | Offline-first open enrichers, Credits, Composers/Compositions/Performances, sub-15 ms Focus, Bookmarks, Tags, Smart Playlists, Local Radio. | Done | [#5](https://github.com/chiay/retrono/issues/5) |
| **M6: Multi-Room & Network Protocols** | ORAT, SlimProto server, headless `retrono-server` / `retrono-bridge` (`8.22 MB` RSS), `--remote` UI, Zone Grouping (`14 µs` skew) & Transfer, WebSocket JSON-RPC API, feature-gated AirPlay/Chromecast/UPnP. | Done | [#6](https://github.com/chiay/retrono/issues/6) |
| **M7: Polish, Packaging & Release** | `v0.1.0-alpha`, atomic DB backup/restore (`VACUUM INTO`), Library Cleanup, `lofty` tag editor & MusicBrainz album identifier, remappable keyboard shortcuts, **About Retrono** (trademark notice & disclaimers), upgrade-safe Windows `.msi`/`.exe` + single-folder Portable `.zip`, macOS Universal `.dmg`, Linux `.deb`/`.AppImage`/Flatpak, release workflow. | Done | [#7](https://github.com/chiay/retrono/issues/7) |
| **M8: Android Local-to-Remote Streaming App** | Standalone Android client (Kotlin/Compose + UniFFI Rust core) indexing local device storage only and streaming PCM/DSD over ORAT to a remote DAC (`retrono-bridge` / `retrono-server`); optional SMB/SFTP/UPnP remote folders post-MVP. | Planned | — |

---

## Quick Start

### Prerequisites

- **Rust `1.101+`** — [`rust-toolchain.toml`](rust-toolchain.toml) pins `1.101.0` (required by `gpui-macros v0.3.0`).
- **Windows** — Works out of the box with WASAPI Exclusive/Shared. Any installed ASIO driver (physical DAC or virtual such as FlexASIO) is automatically enumerated in the Audio Output Zone picker.
- **macOS** — Xcode Command Line Tools (`xcode-select --install`).
- **Linux (Debian/Ubuntu)**:
  ```bash
  sudo apt-get install -y \
    build-essential libasound2-dev libxkbcommon-dev libxkbcommon-x11-dev \
    libxcb1-dev libx11-dev libx11-xcb-dev libwayland-dev libfontconfig1-dev \
    libvulkan-dev pkg-config
  ```

For milestone-specific, optional-feature, and packaging dependencies (with install & uninstall guides), see [docs/DEV_TOOLS.md](docs/DEV_TOOLS.md).

### Build & Run

```bash
# Clone the repository
git clone https://github.com/chiay/retrono.git
cd retrono

# Launch the desktop application (zero sign-in, unified local mode)
cargo run -p retrono

# Connect desktop UI to a remote headless retrono-server
cargo run -p retrono -- --remote 192.168.1.50:9400

# Run the headless Core daemon (ORAT :9400, SlimProto :3483, WS JSON-RPC :9402)
cargo run -p retrono-server-app -- --name "Studio Core"

# Run portable single-folder mode (keeps DB, artwork, backups, and temp files strictly in ./data)
cargo run -p retrono -- --portable

# Build Windows portable ZIP package locally
./packaging/windows/build-portable.ps1 -Version 0.1.6-alpha

# Build with optional AAC decoding (disabled in royalty-free default builds)
cargo build --release -p retrono --features aac

# Run the full workspace test suite
cargo test --workspace

# Build the entire workspace
cargo build --workspace
```

For multi-device setups (such as playing local music from your laptop to a Raspberry Pi DAC & speakers), headless servers, multi-room grouping, and firewall ports, see [docs/REMOTE_PLAYBACK.md](docs/REMOTE_PLAYBACK.md).

### Backup, Restore & Portable Migration

Open **Settings → Database Backup, Restore & Cleanup**:

- **Create Backup** writes an atomic SQLite snapshot to `<Data Dir>/backups/retrono-backup-<timestamp>.db`.
- **Backup to…** saves a `.db` snapshot to any custom location (for example, an external drive or cloud folder).
- **Restore from Backup…** opens a file picker to load any `.db` backup file from the current installation, another machine, or another portable folder, then asks for inline confirmation (**Confirm Restore**). Integrity is checked, older schemas are migrated automatically, and profiles, settings, DSP, shortcuts, and the library reload live.
- **Restore Latest** appears automatically whenever a `.db` backup exists in `<Data Dir>/backups/` (persisted across restarts) and uses the same inline confirmation step.

**Moving or upgrading a Portable version:**

- **Full transfer (recommended):** Close Retrono and copy the entire `data/` folder (`library.db`, `artwork/`, `backups/`, `opra_database_v1.jsonl`) into the new portable folder.
- **Database-only restore:** Launch the new portable build, open **Settings → Database Backup, Restore & Cleanup → Restore from Backup…**, select a `.db` file from the old `data/backups/` folder, confirm, and run **Rescan Library** if cover art needs to be regenerated.

---

## Documentation

| Document | Description |
| :--- | :--- |
| [docs/SPEC.md](docs/SPEC.md) | Product & UX specification, visual design tokens, and interaction flows. |
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | Deep technical architecture, subsystem trade-offs, and threading model. |
| [docs/ROADMAP.md](docs/ROADMAP.md) | Phased milestone deliverables and objective verification gates. |
| [docs/REMOTE_PLAYBACK.md](docs/REMOTE_PLAYBACK.md) | Multi-device setup, remote playback (e.g. laptop to Raspberry Pi DAC), headless Core, multi-room sync, and firewall ports. |
| [docs/TOOLS.md](docs/TOOLS.md) | Optional build features and third-party audio tools reference. |
| [docs/DEV_TOOLS.md](docs/DEV_TOOLS.md) | Platform toolchains and packaging dependencies (install & uninstall guide). |

---

## License & Principles

<img src="docs/assets/retrono-logo.png" alt="Retrono Icon" width="64" align="right" />

- **License:** [Apache-2.0](LICENSE) — see [NOTICE](NOTICE) and [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md). Dependencies use permissive licenses (`Apache-2.0`, `MIT`, `BSD`, `ISC`, `Zlib`, `CDLA-Permissive-2.0`, etc.) plus weak file-level copyleft **`MPL-2.0`** (`symphonia`, `dwrote`, `option-ext`), with zero GPL/AGPL crates (enforced via `cargo-deny` and [deny.toml](deny.toml)).
- **Third-Party Data Attributions:** Optional [OPRA](https://github.com/opra-project/OPRA) headphone EQ presets and [Wikipedia](https://www.wikipedia.org/) artist biographies are licensed under **CC BY-SA 4.0**. ASIO is a trademark of Steinberg Media Technologies GmbH (Retrono uses the clean-room, MIT-licensed `azo` crate without the Steinberg ASIO SDK).
- **Privacy:** Local-first by design. Optional metadata enrichers are user-toggleable, cached locally in SQLite, and offline mode runs cleanly with zero errors.
- **Open Standards:** Built on transparent, community-driven formats and specifications (FLAC, DSD/DoP, OPRA, MusicBrainz, LRCLIB, Radio Browser, Chromaprint, SlimProto).
