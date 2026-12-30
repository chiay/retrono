# Retrono — Phased Implementation Roadmap

> Each milestone has explicit deliverables and objective verification gates before advancing.

---

## Milestone Overview

```mermaid
flowchart LR
    M0["M0: Foundation & CI (Done)"] --> M1["M1: Bit-Perfect Audio\n& Signal Path (Done)"]
    M1 --> M2["M2: Library Engine\n& Core UI (Done)"]
    M2 --> M3["M3: Analysis, Waveforms\n& Queue (Done)"]
    M3 --> M4["M4: Retrono DSP, OPRA\n& Windows ASIO (Done)"]
    M4 --> M5["M5: Graph Metadata,\nClassical & Focus (Done)"]
    M5 --> M6["M6: Multi-Room,\nORAT & SlimProto (Done)"]
    M6 --> M7["M7: Polish, Packaging\n& Release (Done)"]
    M7 --> M8["M8: Android Local-to-Remote\nStreaming App (Planned)"]
```

---

## M0: Foundation & CI *(Completed)*
**Goal:** Establish the multi-crate workspace, cross-platform GPUI shell, and automated CI builds before writing domain logic.

- **Scope & Deliverables:**
  - Workspace `Cargo.toml` with 9 library crates (`retrono-core`, `retrono-db`, `retrono-audio`, `retrono-dsp`, `retrono-library`, `retrono-metadata`, `retrono-transport`, `retrono-server`, `retrono-ui`), 3 app binaries (`retrono`, `retrono-server`, `retrono-bridge`), and minimal core trait seams in `retrono-core` (`AudioDecoder`, `OutputBackend`, `DspStage`, `LibraryStore`, `MetadataProvider`, `NetworkTransport`).
  - Blank **`gpui-kit` (`gpui-component`)** desktop shell featuring Dark/Light/System theme tokens, custom native titlebar (macOS traffic lights / Windows & Linux caption buttons), collapsible sidebar skeleton, and persistent bottom playbar skeleton — keeping code and comments minimal.
  - GitHub Actions CI matrix targeting **Windows**, **macOS**, and **Linux**.
- **Verification & Exit Criteria:**
  - `cargo build --workspace` and `cargo test --workspace` pass cleanly on all 3 OSes.
  - GPUI window renders at 60/120 FPS with live Dark/Light theme switching.

---

## M1: Bit-Perfect Playback & Signal Path *(Completed)*
**Goal:** Prove rock-solid, zero-dropout, bit-perfect audio playback and transparent Signal Path reporting on all 3 platforms.

- **Scope & Deliverables:**
  - `retrono-audio` with `symphonia` royalty-free default codecs (`FLAC`, `ALAC`, `WAV`, `AIFF`, `MP1/MP2/MP3`, `Ogg Vorbis`, `PCM`, `ADPCM`; patent-encumbered **AAC** opt-in via `--features aac`) + pure-Rust DSF/DFF parser and DoP v1.1 packer + optional feature-gated **`ffmpeg`** fallback decoder (`WavPack`, `APE`, `SACD ISO`, HLS).
  - Lock-free `rtrb` SPSC ring-buffer pipeline (Decoder → DSP passthrough → Callback) with zero callback allocations/locks.
  - Dual-decoder gapless playback + configurable Resync Delay (`0–5000 ms`).
  - Direct OS exclusive backends behind `OutputBackend` (no `cpal` primary): Windows **`wasapi` Exclusive & Shared** (ASIO promoted to first-class Windows backend in M4), macOS **`coreaudio-rs` Hog/Integer Mode**, Linux **`alsa` `hw:`** / **`pipewire-rs`**.
  - Live **Signal Path** state engine (4 exact color tiers: Purple / Blue / Green / Yellow) + bottom Playbar controls & Signal Path popover UI.
- **Verification & Exit Criteria:**
  - Bit-exact verification against reference WAV/FLAC/DSF test fixtures (SHA-256 match on loopback/virtual sink).
  - Zero dropouts during stress tests.
  - Signal Path accurately differentiates Lossless (Purple), Enhanced (Blue), High Quality (Green), and Low Quality (Yellow).

---

## M2: Library Engine & Core Browsing UI *(Completed)*
**Goal:** Deliver fast local indexing, scalable storage, and smooth 120 FPS browsing across massive collections.

- **Scope & Deliverables:**
  - `retrono-db` **`rusqlite` (`bundled`)** + `WAL` + `mmap` + `FTS5` + **`sqlite-vec`** core graph schema, migrations, covering indexes, and serialized batched writer thread.
  - `retrono-library` parallel scanner (`lofty`) + incremental live filesystem watcher (`notify`).
  - Multi-disc handling and Album Version deduplication/grouping (`is_primary`).
  - Tiered background JPEG (q85) artwork thumbnail generator (`256 px` / `512 px`) + 3-byte `.rgb` dominant color sidecar (for zero-decode cold restarts) + bounded LRU texture cache.
  - GPUI virtualized views: `Home` (initial stats/recent sections), `Albums` grid, `Tracks` table, `Artists`, `Genres`, `Folders` browser, **Album Detail**, **Artist Detail**, and **Global Instant Search** dropdown + results page.
- **Verification & Exit Criteria:**
  - Index 25,000 tracks in `< 30 s`.
  - Virtualized grid/table scrolls smoothly at 120 FPS with `< 300 MB` RAM.
  - Live file additions/edits/deletions reflect in the UI within `2 s`.

---

## M3: Audio Analysis, Waveforms & Queue *(Completed)*
**Goal:** Complete everyday listening ergonomics with loudness analysis, interactive waveforms, full queue workflows, and OS integration.

- **Scope & Deliverables:**
  - Background + on-demand analyzer using `ebur128` (track/album LUFS, True Peak, Dynamic Range `DR`, silence boundaries, 2048-bin waveform peak envelopes) + pure-Rust `rustfft` 23D acoustic feature vectors persisted in **`sqlite-vec`**.
  - Custom GPU `canvas` **Waveform Seekbar** with hover scrub tooltip and elapsed/remaining tabular timestamps.
  - Full **Queue** (drag-and-drop reorder, past history, save-to-playlist, clear, shuffle, repeat) and configurable **Play Actions**.
  - **Now Playing** full-window stage (Album Art, Artist Photo, Lyrics, Bio/Review/Credits, Large Waveform) + 10-foot **Display Mode**.
  - **Listen Later** inbox, **History** log, **Local Profiles** switcher, sleep timer, Volume Leveling, Crossfade, and OS media keys/overlays via `souvlaki`.
- **Verification & Exit Criteria:**
  - Computed LUFS/DR values match reference `ffmpeg`/`ebur128` output within `±0.1 dB`.
  - Gapless and crossfade transitions verified click-free.
  - Media keys & OS Now Playing metadata verified on Windows (SMTC), macOS (MediaPlayer), and Linux (MPRIS2).

---

## M4: Retrono DSP Suite, OPRA & Windows ASIO *(Completed)*
**Goal:** Deliver studio-grade 64-bit `f64` per-zone signal processing with full OPRA headphone profile integration and first-class Windows ASIO hardware output alongside WASAPI.

- **Scope & Deliverables:**
  - `retrono-dsp` atomic-swap (`arc-swap`) 64-bit `f64` pipeline with coefficient ramping and TPDF dither/noise shaping on integer output.
  - All 8 DSP stages:
    1. **Headroom Management** + live clipping LED
    2. **Sample Rate Conversion (SRC)** via `rubato` + DSD↔PCM / SDM options
    3. **Parametric EQ** + GPU `canvas` interactive `20 Hz – 20 kHz` logarithmic curve editor with draggable nodes
    4. **OPRA Headphone EQ** (`opra-project/OPRA` JSONL sync, searchable catalog, one-click apply)
    5. **Convolution** (partitioned FFT via `realfft`, `.wav` & REW `.cfg`/`.zip`, true-stereo 4-ch)
    6. **Speaker Setup** (delay, gain, polarity, L/R swap)
    7. **Crossfeed** (BS2B, Chu Moy, Jan Meier, Custom)
    8. **Procedural EQ** (configurable node/routing chain)
  - Per-zone DSP presets and live **Processing Speed (`XX.Xx`)** readout in Signal Path.
  - **Windows ASIO Output Backend:**
    - Pure-Rust, MIT-licensed COM-based Windows ASIO backend (`azo`, zero Steinberg SDK dependency) enabled by default alongside WASAPI behind `OutputBackend`.
    - Unified Windows multi-backend device enumeration (`WASAPI` Exclusive/Shared + installed `ASIO` drivers via `HKLM\SOFTWARE\ASIO`) with backend badges in Device Picker & Audio Settings and seamless per-zone switching.
    - Lock-free `rtrb` callback integration (zero allocations/locks), full ASIO PCM sample types (`Int16LSB`, `Int24LSB`, `Int32LSB`, `Float32LSB`, `Float64LSB`), automatic sample-rate switching + Resync Delay, **Native ASIO DSD** (`ASIOIoFormat` / `DSDInt8LSB1` / `DSDInt8MSB1`) + **DoP v1.1** fallback, `kAsioResetRequest` / buffer-size change recovery, and **Open ASIO Control Panel** action in Device Setup.
    - Signal Path reporting: Purple (`Lossless`) on bit-perfect ASIO path, Blue (`Enhanced`) when DSP or Volume Leveling is active.
- **Verification & Exit Criteria:**
  - Impulse-response and sine-sweep FFT tests match analytical magnitude/phase within `±0.05 dB`.
  - Live dragging of EQ nodes causes zero clicks/pops.
  - Processing speed telemetry accurately tracks real-time DSP load; DSD+DSP auto-conversion reports accurately in Signal Path.
  - Windows Device Picker enumerates WASAPI and installed ASIO drivers concurrently and switches cleanly without leaks or audio glitches.
  - Bit-exact PCM and Native DSD / DoP playback verified on an ASIO driver (physical DAC or virtual ASIO driver such as FlexASIO), including clean recovery from sample-rate changes and `kAsioResetRequest` callbacks.

---

## M5: Graph Metadata, Classical & Focus *(Completed)*
**Goal:** Deliver deep library intelligence — hyperlinked credits, classical works/performances, Focus filtering, and local discovery.

- **Scope & Deliverables:**
  - `retrono-metadata` optional, user-toggleable enrichers with offline SQLite caching: **MusicBrainz**, **Cover Art Archive**, **Wikipedia/Wikidata**, **LRCLIB** (time-synced lyrics), and **Radio Browser** (plus optional **`rusty-chromaprint` / AcoustID** album identification and Discogs/Last.fm API keys).
  - Hyperlinked **Credits** across Albums, Tracks, and Artists.
  - Classical **Composers** & **Compositions (Works / Performances)** views + multi-strategy Work/Movement parser and manual editor.
  - Full **Focus** faceted filter bar (Include/Exclude toggles, boolean AND/OR, Release Date histogram, all library/audio facets) + **Bookmarks**.
  - **Tags**, **Playlists**, rule-based **Smart Playlists**, **Live Radio** / **My Live Radio**, and hybrid **`sqlite-vec` + metadata-graph Local Radio & Daily Mixes**.
- **Verification & Exit Criteria:**
  - Multi-movement classical works group cleanly across real-world test collections.
  - Complex Focus queries execute in `< 15 ms` on a 100k-track synthetic benchmark database.
  - Disconnecting network / enabling offline mode produces zero errors or broken UI states.

---

## M6: Multi-Room & Network Protocols (`ORAT` + `SlimProto`) *(Completed)*
**Goal:** Unlock distributed Core / Control / Endpoint topology and day-one compatibility with existing audiophile streamers over open local-network protocols.

- **Scope & Deliverables:**
  - `retrono-transport` implementing **ORAT** (`mdns-sd` discovery, TCP `postcard` control, UDP sequence-numbered audio with NACK retransmit, endpoint-clock-slave jitter buffer, `rubato` multi-room drift compensation) behind `NetworkTransport`.
  - Built-in **SlimProto (Squeezelite server)** output backend for bit-perfect PCM/DSD playback to existing streamers (**WiiM**, **RoPieee**, **piCorePlayer**, **Volumio**, Raspberry Pi Squeezelite).
  - Standalone **`retrono-server`** headless daemon and minimal **`retrono-bridge`** endpoint binary.
  - `--remote` desktop UI mode connecting to a remote `retrono-server`.
  - **Zone Grouping** (clock-synced multi-room), **Zone Transfer** (live queue + position handoff), and **WebSocket JSON-RPC Extension API**.
  - Feature-gated optional third-party output plugins: AirPlay 2 (RAOP), Chromecast, OpenHome/UPnP/DLNA.
- **Verification & Exit Criteria:**
  - Multi-zone grouped playback remains synchronized within `< 1 ms` over LAN.
  - Bit-perfect PCM/DSD playback verified against a Squeezelite/WiiM/RoPieee endpoint.
  - Zone Transfer hands off active track, position, and queue cleanly without losing queue state.
  - `retrono-bridge` runs under `15 MB` RSS during continuous PCM/DSD streaming.

---

## M7: Polish, Packaging & Release *(Completed)*
**Goal:** Complete full Settings ergonomics, cross-platform installers, accessibility, and production QA.

- **Scope & Deliverables:**
  - Full Settings suite completion: atomic DB Backup & Restore (`VACUUM INTO`), Library Cleanup, in-app tag editor & album identifier, remappable Keyboard Shortcuts.
  - Cross-platform packaging & installers:
    - **Windows Installer (`.msi` / `.exe`):** Installs binaries cleanly under Program Files with a stable `UpgradeCode` / in-place upgrade flow that **never** overwrites, resets, or affects existing user library files, database, artwork cache, or configuration (`%LOCALAPPDATA%\retrono\`).
    - **Windows Portable (`.zip`):** Self-contained single-folder distribution (activated via `portable.marker` or `--portable`) where **every file** (`retrono.exe`, `retrono-server.exe`, `retrono-bridge.exe`, `data/library.db`, artwork cache, OPRA cache, config, logs, and temp files) sits strictly inside that one folder — zero writes to `%APPDATA%`, `%LOCALAPPDATA%`, `%TEMP%`, or the Windows Registry.
    - **macOS:** Universal `.dmg` (Apple Silicon + Intel)
    - **Linux:** `.AppImage`, `.deb`, and Flatpak manifest
  - Accessibility pass (keyboard navigation, focus rings, contrast audit across Dark/Light themes) and final performance/memory audit.
  - Post-`v0.1.0-alpha` through `v0.1.6-alpha` polish: Linux ARM64 (`aarch64`) headless packages (`.deb` / `.tar.gz` with systemd units), macOS Apple Silicon universal signed `.dmg`, Windows embedded executable icons, Apache-2.0 / MPL-2.0 / CC BY-SA 4.0 compliance + `cargo-deny` CI gate, styled format/`Hi-Res`/`MIX` badges & track bitrate display, synced Audio Output Zone mode reporting (including WASAPI Exclusive fallback surfacing), artwork isolation + default cover, UI/play-action persistence, window-level slider/EQ/waveform drag scrubbing, Display Mode controls, Device Picker Network tab, single-scrollbar polish, tooltips & cleanup confirmation, OS media key idempotency, per-profile preferences with profile rename/delete, cross-portable backup/restore file picker & live Core sync, sequential Play Across Albums + Spotify-style Shuffle/Repeat All/One controls, and scroll-pinned simplified Album Detail header for overflowing track lists.
- **Verification & Exit Criteria:**
  - Clean install and playback verified on Windows 11, macOS (Apple Silicon & Intel), and Linux (Wayland & X11).
  - Windows Portable mode verified to keep 100% of files inside its single folder with zero external writes.
  - Windows Installer upgrade path verified to preserve existing library database, artwork cache, and user config untouched across updates.
  - Database backup → wipe → restore round-trip verified lossless.

---

## M8: Android Local-to-Remote Streaming App *(Planned — Future)*
> *Implementation deferred — existing implemented milestones (M0–M7) remain the active focus.*

**Goal:** Deliver a standalone Android app dedicated exclusively to playing local on-device music storage remotely by streaming bit-perfect PCM/DSD over LAN to a remote Retrono DAC endpoint (`retrono-bridge` or `retrono-server` with an embedded ORAT endpoint), without depending on a remote Core's library.

- **Scope & Deliverables:**
  - **Core & endpoint prep:** Seekable `MediaSource` / raw file-descriptor (`open_fd`) decoder input in `retrono-audio` for Android Scoped Storage, plus an optional `--enable-endpoint` flag on `retrono-server` to embed `OratEndpointServer` directly.
  - **`crates/retrono-mobile-ffi`:** Thin UniFFI (`cdylib` via `cargo-ndk`, `arm64-v8a` / `x86_64`) bridge reusing `retrono-core`, `retrono-audio`, `retrono-dsp`, and `retrono-transport` (`OratOutputBackend`).
  - **`apps/retrono-android`:** Kotlin + Jetpack Compose UI indexing local on-device storage only (`MediaStore` / Storage Access Framework), native Android `NsdManager` discovery for `_retrono-endpoint._tcp.` (+ manual `host:port` fallback), remote DAC & Exclusive/Shared mode selection, Now Playing + Signal Path, Media3 `MediaSession` Foreground Service, `WakeLock` + `WifiLock` Doze resilience, and Wi-Fi-tuned ORAT jitter buffer (`150–250 ms`).
  - *Nice-to-have (post-MVP):* Remote folder browsing via SMB, SFTP/SSH, and UPnP/DLNA over the same seekable decoder stream; optional lossless FLAC-over-ORAT wire compression; optional local phone/USB-DAC output (`oboe`).
- **Verification & Exit Criteria:**
  - Local FLAC/WAV/DSF files from Android Scoped Storage stream cleanly over LAN/Wi-Fi to a remote `retrono-bridge` DAC with zero dropouts while screen-off (Doze).
  - Library strictly recognizes local device storage (does not sync or require a remote Core library).
  - Remote DAC listing, Exclusive/Shared switching, transport controls, and Signal Path reporting match desktop ORAT behavior.
