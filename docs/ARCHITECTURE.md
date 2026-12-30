# Retrono — Technical Architecture

> **Status:** v0.1.6-alpha (M0–M7 Complete; M8 Planned)  
> **Stack:** Rust + GPUI (`gpui-kit` / `gpui-component`) + SQLite (`rusqlite` + WAL + FTS5 + `sqlite-vec`) + `symphonia` (opt-in `--features aac`, optional `--features ffmpeg`) + pure-Rust `ebur128` & `rustfft` (23D acoustic vectors) + ORAT & SlimProto  
> **Platforms:** Windows (DirectX 11/12, WASAPI/ASIO), macOS (Metal, CoreAudio), Linux (Vulkan, ALSA/PipeWire)

---

## 1. Cargo Workspace Layout

The audio engine, DSP suite, library database, and server state machine are strictly decoupled from GPUI. This enables the unified desktop binary, a headless server daemon, and an ultra-lightweight network endpoint daemon from the same workspace.

```text
retrono/
├── Cargo.toml                  # Workspace manifest & shared dependency versions
├── rust-toolchain.toml         # Pinned Rust toolchain (1.101.0)
├── deny.toml                   # cargo-deny license policy configuration
├── LICENSE                     # Apache License 2.0
├── NOTICE                      # Third-party software & CC BY-SA 4.0 attributions
├── THIRD_PARTY_LICENSES.md     # Detailed dependency license inventory
├── docs/                       # Product spec, architecture, roadmap, and guides
├── packaging/                  # Windows (.nsi/.wxs/portable), macOS (.dmg), Linux (.deb/AppImage/Flatpak)
├── crates/
│   ├── retrono-core/           # Domain types, IDs, Focus AST, DSP configs, SignalPath, Events
│   ├── retrono-db/             # SQLite (WAL + FTS5 + sqlite-vec) graph schema, migrations, backup
│   ├── retrono-audio/          # Lock-free real-time playback engine, decoders, OS hardware backends
│   ├── retrono-dsp/            # Retrono 64-bit f64 DSP pipeline (EQ, SRC, Convolution, Crossfeed, SDM, OPRA)
│   ├── retrono-library/        # FS watcher, tag scanner (lofty), analysis (ebur128/rustfft), classical parser
│   ├── retrono-metadata/       # Async enrichers (MusicBrainz, CoverArt, Wikipedia, LRCLIB, Radio)
│   ├── retrono-transport/      # ORAT & SlimProto network audio protocols
│   ├── retrono-server/         # Core state machine, Zone/Queue manager, Local Radio, Extensions API
│   └── retrono-ui/             # GPUI desktop client (views, components, GPU canvases, image cache)
└── apps/
    ├── retrono/                # Unified desktop app (embedded Core + GPUI UI + Local Outputs)
    ├── retrono-server/         # Headless Core daemon (Linux/NAS/macOS/Windows)
    └── retrono-bridge/         # Minimal ORAT audio endpoint daemon (~8.2 MB RSS streaming)
```

### Crate Dependency Direction
- `retrono-core` has zero I/O, DB, or UI dependencies.
- `retrono-dsp` depends only on `retrono-core` + pure math/FFT/SRC crates.
- `retrono-audio` depends on `retrono-core` and `retrono-dsp`.
- `retrono-db` depends only on `retrono-core` + `rusqlite` (+ `sqlite-vec`).
- `retrono-library` depends on `retrono-core`, `retrono-db`, `retrono-audio`, and `retrono-dsp` (for decoding and DSD→PCM during analysis).
- `retrono-metadata` depends on `retrono-core` and `retrono-db`.
- `retrono-transport` depends on `retrono-core` and `retrono-audio`.
- `retrono-server` orchestrates `retrono-db`, `retrono-library`, `retrono-metadata`, `retrono-audio`, `retrono-dsp`, and `retrono-transport`.
- `retrono-ui` communicates exclusively via typed command/event channels against `retrono-server` (in-process for unified mode, or over ORAT TCP control for `--remote` mode).

### 1.1 Engineering Principles (Modularity, Performance & Minimal Code)
- **Explicit Trait Seams:** Each major subsystem sits behind a small, focused trait (`AudioDecoder`, `OutputBackend`, `DspStage`, `LibraryStore`, `MetadataProvider`, `NetworkTransport`) so every crate stays independently testable, replaceable, and maintainable without tight coupling.
- **Minimal Code Policy:** Write the smallest clean, idiomatic Rust needed to fulfill requirements. Avoid speculative abstractions, generic wrappers, premature plugin systems, or unnecessary boilerplate layers.
- **Minimal Comments Policy:** Rely on clear types, module structure, and descriptive names. Add concise comments *only* for non-obvious invariants (real-time audio callback safety, `unsafe` OS/COM/FFI blocks, DSP math derivations, binary wire formats).

---

## 2. Real-Time Audio Engine (`retrono-audio`)

```mermaid
flowchart LR
    File["Local File / Stream"] --> Dec["Decoder Thread\n(symphonia + DSF/DFF)"]
    Dec -->|"SPSC RingBuffer (rtrb)"| DSP["DSP Thread (f64)\nRetrono DSP"]
    DSP -->|"SPSC RingBuffer (rtrb)"| Out["Audio Callback Thread\n(Lock-Free, Zero Alloc)"]
    Out --> Win["Windows:\nWASAPI Excl / ASIO"]
    Out --> Mac["macOS:\nCoreAudio Hog / Int"]
    Out --> Lin["Linux:\nALSA hw: / PipeWire"]
    Out --> Net["Network:\nORAT / SlimProto / AirPlay"]
    DSP -.->|"Atomic Triple-Buffer"| SP["Signal Path & Speed Telemetry"]
```

### 2.1 Strict Real-Time Invariants
The OS audio callback thread must enforce:
- **Zero heap allocations** (`Vec::push`, `Box::new`, `String`, etc. forbidden)
- **Zero mutex/rwlock acquisitions**
- **Zero filesystem or network I/O**
- **Zero logging or panicking**

All inter-thread sample transfers use lock-free SPSC ring buffers (`rtrb`). Live DSP parameter edits construct a new immutable coefficient snapshot off-thread and swap it in atomically via `arc-swap` with smooth per-sample parameter ramping to prevent clicks or pops. Telemetry (peak levels, clipping flags, Signal Path stage status, and processing speed) publishes via an atomic triple-buffer.

### 2.2 Decoders & Supported Formats (`AudioDecoder` Trait)
Hybrid strategy keeping pure-Rust builds effortless while covering archival formats:
- **Default — `symphonia` (pure Rust):** Royalty-free codecs only — FLAC, ALAC, WAV, AIFF, MP1/MP2/MP3, Ogg Vorbis, PCM, and ADPCM — up to 32-bit integer / 32-bit float and 768 kHz. Patent-encumbered **AAC** decoding is disabled by default in pre-built releases and opt-in at compile time via `--features aac`.
- **Default — Custom Pure-Rust DSF / DFF (DSDIFF) Parser:** DSD64, DSD128, DSD256, DSD512.
  - **Native DSD:** Direct raw bitstream output on ALSA (`SND_PCM_FORMAT_DSD_U32_LE/BE`) and ASIO DSD.
  - **DoP (DSD over PCM) v1.1:** Encapsulates raw DSD bytes inside 24-bit PCM containers using alternating `0x05` / `0xFA` marker bytes for WASAPI Exclusive, CoreAudio Hog, and ALSA.
  - **DSD → PCM:** Multistage low-pass FIR decimation to `88.2 / 176.4 / 352.8 kHz` 64-bit float (`f64`) when the DAC lacks DSD capability or when DSP stages are active.
- **Optional — Feature-Gated `ffmpeg` Fallback (`--features ffmpeg`):** Via `ffmpeg-next` (or user-installed system `ffmpeg` plugin) strictly for exotic formats outside `symphonia`: **WavPack (`.wv`)**, **Monkey's Audio (`.ape`)**, **SACD ISO**, WMA, AC3/DTS, and complex HLS/DASH radio streams.

### 2.3 Platform Bit-Perfect Output Backends (`OutputBackend` Trait)
> **Design Decision:** **`cpal` is NOT used as the primary audio I/O layer** because its Windows WASAPI backend only supports Shared Mode (plus APO-bypass `RAW`), lacking true hardware-lock Exclusive Mode and DAC sample-rate switching. Instead, `retrono-audio` implements thin direct OS backends modeled on **CamillaDSP's** proven Rust architecture.

| OS | Primary Bit-Perfect Backend | Fallback / Shared Backend | Key Hardware Capabilities |
| :--- | :--- | :--- | :--- |
| **Windows** | `wasapi` (Event-Driven **WASAPI Exclusive Mode**) + `azo` (pure-Rust MIT COM **ASIO**, zero Steinberg SDK) | WASAPI Shared Mode (per-track sample rate with autoconvert; Exclusive gracefully falls back to Shared with synced zone/playbar status and warning banner) | Exact `WAVEFORMATEXTENSIBLE` negotiation, `GetDevicePeriod` alignment, `AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED` retry, automatic sample-rate switching, DoP. Unified WASAPI + ASIO device enumeration (ASIO labeled `"ASIO"` only, without Exclusive/Shared suffix), lock-free ASIO buffer-switch callback, PCM (`Int16/24/32`, `Float32/64`), Native ASIO DSD & DoP v1.1, `kAsioResetRequest` recovery, driver Control Panel launch. |
| **macOS** | `coreaudio-rs`: **Hog Mode** (`kAudioDevicePropertyHogMode`) + **Integer Mode** | CoreAudio Shared Mode | `kAudioDevicePropertyNominalSampleRate` switching with listener synchronization, DoP, unplug & sleep recovery guards. |
| **Linux** | Direct `alsa` (`hw:CARD,DEV` → `plughw:CARD,DEV` → `default` fallback chain) bypassing mixers | **PipeWire** (`--features pipewire`) with dynamic rate matching (`allowed-rates`) | Bit-perfect PCM, Native DSD (`DSD_U32_LE/BE`), DoP, `EPIPE` xrun recovery, graceful `EBUSY` detection when PipeWire owns device. |

### 2.4 Gapless Playback & Resync Delay
- Dual-decoder lookahead pre-decodes the next queued track into a staging buffer before the current track completes.
- **Same format / sample rate:** Samples splice seamlessly in the decode ring buffer with zero audible gap.
- **Format / sample rate change:** The hardware stream drains cleanly, negotiates the new clock rate, and waits for the user-configured **Resync Delay** (`0–5000 ms`) before pushing samples so external DAC mute relays do not clip the opening transient.

---

## 3. Retrono 64-Bit DSP Pipeline (`retrono-dsp` — `DspStage` Trait)

All internal audio processing operates on a **64-bit floating-point (`f64`)** planar bus composed as a minimal chain of `DspStage` processors. **CamillaDSP's** open-source Rust codebase serves as the architectural reference for partitioned convolution, dithering, and OS backend quirks, while `retrono-dsp` stays a clean embeddable pure-Rust library (avoiding standalone daemon/YAML coupling and `libsoxr` C dependencies).

| Stage / Algorithm | Crate / Method | Engineering Details |
| :--- | :--- | :--- |
| **Parametric & Procedural EQ** | Cascaded `f64` TDF-II Biquads | RBJ Audio EQ Cookbook + Butterworth / Linkwitz-Riley crossovers; smooth coefficient ramping on live drag; arbitrary node graph routing for Procedural EQ. |
| **Sample Rate Conversion (SRC)** | `rubato` | Synchronous FFT & polyphase sinc interpolators; selectable Linear Phase vs. Minimum Phase and filter steepness; DSD→PCM decimation + optional PCM→DSD SDM re-modulation. |
| **Convolution** | `realfft` / `rustfft` | Partitioned overlap-save convolver (zero-latency head + uniform/non-uniform tail partitions) supporting room-correction IRs up to 512k taps and true-stereo 4-channel matrices; parses `.wav` and REW `.cfg`/`.zip`. |
| **Crossfeed** | Custom `f64` filter network | BS2B, Chu Moy, Jan Meier, and Custom cutoff/feed profiles simulating speaker imaging on headphones. |
| **Speaker Setup** | Ring delay + gain matrix | Per-channel fractional/sample delay, gain trim, polarity invert, L/R swap. |
| **Headroom & Volume Leveling** | `ebur128` + gain stage | ITU-R BS.1770-4 loudness & True Peak analysis; atomic peak clipping detector; smooth ramping. |
| **Output Quantization** | TPDF Dither + Noise Shaping | Applied strictly on final conversion from `f64` to 16-bit / 24-bit integer output (bypassed completely on bit-perfect Purple path). |

### DSD + DSP Interaction Rule
1-bit DSD cannot traverse PCM biquads or FFT convolution directly. Whenever any PCM DSP stage (EQ, Volume Leveling, Crossfeed, Convolution, etc.) is enabled on a DSD stream, `retrono-dsp` automatically inserts a `DSD → 64-bit Float PCM` decimation stage (and optional `PCM → DSD` SDM stage on output if requested by device config). Every inserted stage is surfaced transparently in **Signal Path** and transitions the indicator from **Purple** to **Blue**.

### Processing Speed Metric
Computed continuously on the DSP thread as:
`processing_speed = wall_clock_audio_duration / actual_dsp_compute_time`
Displayed in Signal Path as `XX.Xx` (e.g., `18.4x`). Values `< 1.0x` indicate real-time underruns.

---

## 4. Database, Ingestion & Metadata Graph

### 4.1 Storage Engine (`retrono-db` — `LibraryStore` Trait)
Embedded **SQLite** via **`rusqlite` (`bundled`)** with **`FTS5`** and **`sqlite-vec`** (registered via `sqlite3_auto_extension`), configured with:
- `PRAGMA journal_mode = WAL` (concurrent UI reads during background scanning/analysis via a WAL read-connection pool)
- `PRAGMA mmap_size` tuned for fast index traversal
- Dedicated **serialized writer thread** with batched transactions so bulk scanning never triggers `SQLITE_BUSY` or stalls UI reads
- `FTS5` virtual tables powering instant prefix/fuzzy Global Search
- **`sqlite-vec`** virtual table storing pure-Rust `ebur128` + `rustfft` 23D acoustic vectors for `< 2 ms` offline k-NN similarity lookup
- Covering composite indexes (`idx_albums_artist`, `idx_album_versions_album_primary`, `idx_tracks_version`, etc.) for sub-10 ms Focus faceted queries across 100k–500k+ tracks
- Atomic, lossless backup & restore via `VACUUM INTO` (with `PRAGMA quick_check` integrity validation, automatic forward schema migration, startup discovery of the latest `.db` backup in `data/backups/`, active-`library.db` self-target guards, and full live `CoreRuntime` state reload + watcher restart)

### 4.2 Core Graph Schema Overview
| Table Group | Tables | Purpose |
| :--- | :--- | :--- |
| **Storage & Files** | `storage_roots`, `files` | Watched paths, mtime, fast content hash, format, sample rate, bit depth, channels, duration, corrupt flag. |
| **Catalog** | `albums`, `album_versions`, `tracks` | Logical albums grouping deduplicated local editions (`is_primary`), multi-disc track entries. |
| **People & Credits** | `people`, `credits` | Unified entity for Artists, Composers, Conductors, Producers, Engineers, Session Musicians; typed `(entity_type, entity_id, person_id, role_category, role_name)` edge table enabling bidirectional hyperlinking. |
| **Classical Works** | `works`, `performances` | Abstract compositions (title, catalog_no, period, form, key, composer_id) linked to contiguous track/movement spans + conductor, ensemble, soloists, venue, recording date. |
| **Taxonomy & User** | `genres`, `entity_genres`, `tags`, `entity_tags` | Parent-child genre hierarchy and user tags. |
| **Collections & State** | `playlists`, `playlist_items`, `smart_playlists`, `bookmarks`, `listen_later`, `profiles`, `profile_prefs`, `play_history` | Standard playlists, serialized Focus AST smart playlists, saved views, discovery inbox, local profiles with per-profile user preferences (`ON DELETE CASCADE`, including playback mode, shuffle, and repeat state), and full playback log. |
| **Analysis & Similarity** | `audio_analysis`, `track_vectors` | Track/album LUFS, true peak, dynamic range (`DR`), silence boundaries (`silence_start_ms`, `silence_end_ms`), quantized `u8` 2048-bin waveform blob, and pure-Rust 23D `rustfft` acoustic feature vectors (`sqlite-vec`) powering offline **Local Radio** & **Daily Mixes**. |

### 4.3 Ingestion, Fingerprinting & Classical Parser (`retrono-library`)
- Parallel directory walking + incremental live monitoring via `notify`.
- Tag extraction via `lofty` (FLAC/Vorbis, ID3v2, MP4/iTunes, APE, WAV/AIFF INFO).
- Background acoustic analysis via pure-Rust `ebur128` + `rustfft` extracting loudness, True Peak, Dynamic Range, waveform envelopes, and 23D acoustic feature vectors (spectral/energy/onset descriptors) into `track_vectors`.
- Optional acoustic fingerprinting via **`rusty-chromaprint` (AcoustID)** to identify untagged or misnamed rips against MusicBrainz.
- Deterministic classical Work/Movement grouping priority:
  1. Explicit tags (`WORK` / `PART`, Apple `©wrk` / `©mvn` / `©mvi`, `MUSICBRAINZ_WORKID`).
  2. Multi-track structural heuristics (shared `COMPOSER` + common title prefix split on `:`, `—`, or Roman numerals).
  3. MusicBrainz recording → work relationship enrichment + in-app manual editing override.
- Album deduplication / version grouping merges matching album editions while allowing manual split/merge/Primary Version selection.

### 4.4 Pluggable Async Metadata Enrichers (`retrono-metadata` — `MetadataProvider` Trait)
All providers are optional, rate-limited, cached locally in SQLite/disk, and toggleable in Settings:
- **MusicBrainz** (recordings, releases, credits, classical works)
- **Cover Art Archive** (high-resolution album covers & booklets)
- **Wikipedia / Wikidata** (artist & composer biographies)
- **LRCLIB** (time-synced `.lrc` and static lyrics)
- **OPRA** (`retrono-dsp/src/opra.rs`, `opra-project/OPRA` JSONL catalog sync & local cache for headphone EQ, CC BY-SA 4.0 — starter profiles isolated in `crates/retrono-dsp/data/starter_eq_profiles.json`)
- **Radio Browser** (global live radio directory)
- Optional user-keyed plugins: **Discogs**, **Last.fm**

---

## 5. Dual-Protocol Network Audio Transport (`retrono-transport` — `NetworkTransport` Trait)

`retrono-transport` adopts a **dual-protocol strategy** uniting bit-perfect endpoint control with immediate hardware streamer compatibility:

### 5.1 ORAT (Open Retrono Audio Transport)
Native first-class protocol used by `retrono-bridge` and `--remote` desktop clients.
- **Discovery:** mDNS / DNS-SD via `mdns-sd` advertising `_retrono-core._tcp` and `_retrono-endpoint._tcp`.
- **Control Plane (TCP + length-prefixed `postcard` frames):**
  - Bidirectional capability negotiation (supported PCM/DSD rates, DoP/native flags, volume control mode, hardware delay).
  - Stream setup/teardown, metadata/state deltas, remote UI commands (`--remote` mode).
- **Audio & Clock Plane (UDP):**
  - Sequence-numbered uncompressed PCM/DSD frames with selective **NACK retransmit**.
  - Deep endpoint jitter buffer (`5–10 s` configurable).
  - **Endpoint-clock-slave pacing:** The endpoint's hardware DAC clock drives consumption; the server paces buffer refill against endpoint demand.
- **Multi-Room Zone Synchronization:**
  - Core elects the highest-priority endpoint clock as group master.
  - Slave endpoints compute offset/drift via periodic round-trip clock timestamps and apply sub-sample asynchronous drift compensation (via `rubato`) targeting `< 100 µs` alignment across LAN.

### 5.2 SlimProto / Squeezelite Server (Built-In)
Compact server-side **SlimProto** implementation behind `NetworkTransport` unlocking day-one bit-perfect PCM (up to 384 kHz) and Native DSD / DoP playback to existing audiophile streamers (**WiiM**, **RoPieee**, **piCorePlayer**, **Volumio**, **Holo Red**, and Raspberry Pi **Squeezelite** endpoints) without requiring custom bridge adoption.

### 5.3 Third-Party Output Plugins (Feature-Gated: `--features airplay,chromecast,upnp`)
Optional AirPlay 2 (RAOP), Chromecast, and OpenHome/UPnP/DLNA drivers.

---

## 6. GPUI Desktop Architecture (`retrono-ui`)

- **Hybrid UI Layer:**
  - **`gpui-kit` (`gpui-component`)** heavily themed with Retrono's color/typography tokens for standard dense desktop widgets (Settings dialogs, virtualized Track tables, popovers, context menus, sliders, inputs, splitters, tooltips).
  - **Raw `gpui` primitives + `canvas`** for Retrono's editorial surfaces (Album Hero, Playbar, Waveform Seekbar, Signal Path, EQ Plotter, Focus Bar).
  - Renders natively on Metal (macOS), DirectX 11/12 (Windows), and Vulkan (Linux).
- **State Management:** Decoupled GPUI `Entity<T>` views and popover subtrees isolate high-frequency playback/scan ticks from library browsing views, paired with `Arc<[_]>` zero-clone `LibrarySnapshot` slices and per-method remote RPC getters:
  - `ShellView` (route stack, history, sidebar state, cached `LibrarySnapshot` slices, search debouncing, keyboard shortcuts, active popovers)
  - `PlaybarView` (active track, elapsed position, waveform, transport controls, output mode label, Signal Path LED)
  - `ScanIndicatorView` (titlebar background scan/analysis progress)
  - `VolumePopoverEntity` (volume slider, mute toggle, sleep timer, leveling/crossfade toggles)
  - `SignalPathPopoverEntity` (live Signal Path graph, Processing Speed, clipping indicator)
  - `DevicePickerEntity` (local/network output selection, grouping, transfer)
- **Async Runtime & Extension API Boundary:** GPUI runs its own foreground/background executor (`gpui::AsyncApp`). `tokio` is strictly confined inside `retrono-server`, `retrono-metadata`, and `retrono-transport`, communicating with `retrono-ui` strictly via **`flume`** channels and triggering `cx.notify()` on state deltas. `retrono-server` exposes a minimal **WebSocket JSON-RPC Extension API**.

### High-Scale UI Performance (100k+ Tracks / 10k+ Albums)
- **Virtualization:** `uniform_list` for tracks, queues, history, and credits; virtualized row-chunked grid for Albums, Artists, and Composers.
- **Tiered Artwork Pipeline:** Background worker decodes embedded/folder/remote art, persists `256 px` and `512 px` JPEG (q85) thumbnails (`{hash}_256.jpg`, `{hash}_512.jpg`) plus a 3-byte `{hash}.rgb` dominant-color sidecar for zero-decode cold restarts, and serves a bounded in-memory cache to GPUI to avoid VRAM exhaustion.

### Custom GPU `canvas` Visualizations
1. **Waveform Seekbar:** High-DPI mirrored/bar peak envelope with played/unplayed gradient, hover cursor, and zero layout thrashing at 60/120 FPS.
2. **Parametric EQ Curve Plotter:** Logarithmic `20 Hz – 20 kHz` grid, combined complex magnitude response curve calculated live from active biquads, per-band shaded fill, and draggable frequency/gain/Q nodes.
3. **Focus Release-Year Histogram:** Interactive brushed/clickable decade/year bars.
4. **Signal Path Node Graph:** Color-coded vertical pipeline with live connector states and telemetry pills.

### OS Desktop Integration
- `souvlaki` for native media keys and OS Now Playing surfaces (Windows SMTC, macOS MediaPlayer, Linux MPRIS2 D-Bus).
- System tray integration (minimize-to-tray, quick play/pause/next).
- OS file drag-and-drop onto watched folders or active queue.

---

## 7. Key Engineering Pitfalls & Mitigations

| Risk / Pitfall | Impact | Mitigation |
| :--- | :--- | :--- |
| **Audio thread glitches / dropouts** | Audible pops, stutters under heavy UI or DB load | Zero allocations/locks/I/O on callback; `rtrb` SPSC ring buffers; stress-test scrolling 50k album grid while playing DSD256 + 131k-tap convolution. |
| **Windows WASAPI Exclusive alignment failures** | Certain USB DACs refuse to open stream | Align buffers to `GetDevicePeriod`, handle `AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED` retry, gracefully fall back with explicit Signal Path badge. |
| **Windows ASIO COM STA & driver resets** | Driver crashes, deadlocks, or silent streams on sample-rate / buffer-size change or cross-thread COM calls | Dedicate a single COM STA (`COINIT_APARTMENTTHREADED`) control thread per active ASIO driver; marshal `kAsioResetRequest` / `kAsioResyncRequest` callbacks off the real-time thread via atomic flags/channels for clean stop → re-init → restart; strictly zero allocations/locks inside `bufferSwitch`. |
| **macOS Hog Mode leaks** | System audio stuck locked after crash/unplug | RAII drop guards, panic hooks, and `kAudioHardwarePropertyDevices` listener cleanup on sleep/unplug. |
| **Linux ALSA `EBUSY` conflict** | Exclusive `hw:` fails when PipeWire holds device | Detect PipeWire automatically; support PipeWire dynamic rate-matching (`allowed-rates`) plus explicit ALSA `hw:` passthrough mode. |
| **DSD + DSP mismatch** | Distortion or silence if DSP runs on 1-bit DSD | Automatically insert `DSD → f64 PCM` stage (plus optional `PCM → DSD` SDM) and surface every step in Signal Path. |
| **GPUI platform & build parity** | Build/render breaks on Linux or Windows HiDPI | Validate all 3 OSes in CI starting at M0; document Vulkan/`libxkbcommon`/`fontconfig`/Wayland/X11 prerequisites; verify DirectX DPI scaling early. |
| **Async runtime coupling** | Deadlocks or executor starvation between `tokio` and GPUI | Isolate `tokio` inside backend crates; bridge strictly with `flume`. |
