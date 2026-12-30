# Retrono — Product & UX Specification

> **Status:** v0.1.5-alpha (M0–M7 Complete; M8 Planned)  
> **Target:** Open-Source, Audiophile-Grade Desktop Music Player & Media Library in Rust + GPUI  
> **Platforms:** Windows, macOS, Linux  
> **Cost & Auth Model:** 100% Free, Open-Source, Local-First (Zero Sign-In, Zero Subscription)

---

## 1. System Model & Design Goals

Retrono uses a distributed three-tier architecture separating storage/processing, UI control, and hardware audio playback — while running out of the box as a single unified desktop application with zero login or configuration friction.

| Layer | Retrono Implementation | Responsibility |
| :--- | :--- | :--- |
| **Core / Server** | Embedded Rust service (`retrono-server`) + SQLite entity graph (`retrono-db`) | Watches local storage, runs audio analysis, resolves metadata graph, executes Precision DSP, manages playback queues and multi-room zones. |
| **Control (Desktop UI)** | GPU-accelerated Rust UI (`retrono-ui`, built on `gpui-kit`) talking to Core over typed `flume` channels (or ORAT TCP in `--remote` mode) | Renders the desktop interface, sends control commands, subscribes to live state deltas. Never touches audio samples directly. |
| **Output / Endpoint** | Direct OS audio backends + **ORAT** (*Open Retrono Audio Transport*) & **SlimProto** | Receives decoded PCM/DSD, negotiates hardware capabilities bidirectionally, owns the master DAC clock (**endpoint-clock-slave** pull model with a 5–10 s endpoint ring buffer over TCP control + UDP audio/clock/retransmit). |
| **Entity-Graph Metadata** | Local file tags + optional open providers + on-device acoustic vectors | Turns flat tags into a cross-linked graph of Artists, Credits, Classical Works/Performances, Reviews, Lyrics, and Local Radio recommendations. |

### Core Pillars
1. **Bit-Perfect Transparency:** Exclusive OS audio bypass (WASAPI Exclusive/ASIO, CoreAudio Hog/Integer, ALSA `hw:`) paired with the **Signal Path** diagnostic popup verifying every bit transformation.
2. **Entity-Graph Metadata & Classical Modeling:** Divorcing abstract musical *Works* and *Performances* from physical disc/track files, with every contributor credit hyperlinked across the entire library.
3. **Faceted Discovery (`Focus`):** Non-modal, multi-criteria filtering with Include/Exclude toggles and boolean logic, saveable as Bookmarks or dynamic Smart Playlists.
4. **Precision Audio Control (Retrono DSP):** Per-zone 64-bit DSP engine with Headroom Management, Sample Rate Conversion, Parametric EQ, OPRA headphone profiles, Convolution, Speaker Setup, Crossfeed, and Procedural EQ.
5. **Distributed Zones & Multi-Room:** Seamless **Zone Transfer** (moving queue + playback position between rooms) and clock-synced **Zone Grouping**.

---

## 2. Open-Source & Free Policy

Retrono is designed to be completely free, private, and usable offline forever:

### Intentionally Absent
- Account creation and sign-in gates
- Subscription, trial, or license verification checks
- Online-required activation or phone-home checks
- Proprietary closed metadata clouds
- Usage analytics and telemetry
- Proprietary mobile cloud relays

### Open-Source Design
- **Unified-by-Default Deployment:** A single desktop binary (`retrono`) embeds Core + GPUI Control + Local Outputs with zero login or activation wizard. Optional headless server (`retrono-server`) and minimal endpoint daemon (`retrono-bridge`) communicate over **ORAT**, while built-in **SlimProto (Squeezelite)** compatibility unlocks existing audiophile streamers (WiiM, RoPieee, piCorePlayer, Volumio) out of the box.
- **Open Metadata Graph (Offline-First):**
  - Primary source: Embedded file tags parsed locally via `lofty`.
  - Optional, user-toggleable open providers: **MusicBrainz** (recordings, releases, works, credits), **Cover Art Archive** (high-res art), **Wikipedia/Wikidata** (biographies), **LRCLIB** (time-synced `.lrc` lyrics), **Radio Browser** (global live radio directory), **OPRA** (`opra-project/OPRA`, CC-BY-SA 4.0 headphone EQ database), and optional **AcoustID (`rusty-chromaprint`)** acoustic fingerprinting for album identification on poorly tagged files.
  - Optional user-supplied API keys for **Discogs** and **Last.fm**.
  - Must operate at 100% functional stability with **no internet connection**.
- **Local Discovery / Local Radio:** On-device hybrid engine combining metadata-graph scoring (shared genres, credits/producers, era, play history) and pure-Rust `rustfft` 23D acoustic feature vectors stored in `sqlite-vec` for offline mood/style similarity.
- **Local Profiles:** Multi-user listening history, favorites, playlists, and Listen Later stored locally with one-click switching — no passwords or authentication.
- **Licensing & Compliance:** Retrono is Apache-2.0 licensed ([`LICENSE`](../LICENSE), [`NOTICE`](../NOTICE), [`THIRD_PARTY_LICENSES.md`](../THIRD_PARTY_LICENSES.md)). Dependencies are permissive plus weak file-level copyleft `MPL-2.0` (`symphonia`, `dwrote`, `option-ext`) enforced via `cargo-deny`. Optional OPRA and Wikipedia content carries visible CC BY-SA 4.0 attributions, and patent-encumbered AAC decoding is opt-in via `--features aac`.

---

## 3. Window Shell & Persistent Chrome

### 3.1 Custom Native Titlebar
- Frameless desktop window integrating platform-native window controls:
  - **macOS:** Inset traffic lights on the left.
  - **Windows / Linux:** Caption buttons (minimize, maximize/restore, close) on the right.
- Drag regions cleanly integrated into the Top Bar while preserving hit-testing for interactive controls.

### 3.2 Top Navigation Bar
- History `Back` / `Forward` navigation stack (`Alt/Ctrl+Left`, `Alt/Ctrl+Right`)
- Sidebar collapse/expand toggle
- **Global Instant Search** (`Ctrl/Cmd+F`): Incremental dropdown grouped by *Top Result*, *Artists*, *Albums*, *Tracks*, *Composers*, *Compositions*, *Playlists*, and *Live Radio*, plus a full Search Results page.
- **Bookmarks** menu: Saves any view + sort order + active Focus filter AST for one-click recall.
- **Background Activity Indicator**: Clickable popover displaying active library scans, audio analysis threads, and metadata enrichment progress with pause/throttle controls.
- **Local Profile Switcher**: Avatar pill opening instant local profile switching and profile management.

### 3.3 Collapsible Left Sidebar
- **`Home`**: Personalized dashboard (greeting, listening stats over 7d / 30d / all-time, Recently Added, Recently Played, locally generated Daily Mixes, Library Overview stats).
- **My Library**
  - `Albums`
  - `Tracks`
  - `Artists`
  - `Composers`
  - `Compositions` (Works)
  - `Genres` (hierarchical tree + view)
  - `Folders` (traditional directory browser with inline audio playback)
- **My Stuff**
  - `Playlists` (standard + rule-based **Smart Playlists**)
  - `Listen Later` (discovery triage inbox)
  - `Tags` (user-defined object tags across albums, tracks, artists, compositions, playlists)
  - `History` (chronological play log with replay/export)
- **Browse**
  - `Live Radio` (global directory + FLAC/AAC/MP3 streams + custom stream URLs)
  - `My Live Radio` (saved/favorited stations)
  - Optional self-hosted server adapters (e.g., Subsonic / Navidrome)
- **Footer**
  - `Settings`

### 3.4 Persistent Bottom Playbar
- **Left Cluster:** Album art thumbnail (click to open **Now Playing**), clickable Track Title and Artist links, Favorite (`Heart`) / Ban toggle, context menu (`...`).
- **Center Cluster:** Transport controls (`Shuffle`, `Prev`, `Play/Pause`, `Next`, `Repeat: Off / All / One`) + **Interactive Waveform Seekbar** rendered on GPU from pre-analyzed peak envelopes with elapsed/remaining timestamps and hover scrub tooltip.
- **Right Cluster:**
  - **Signal Path LED** (glowing color-coded status dot opening the Signal Path popover)
  - **Queue** button (with remaining track count)
  - **DSP** quick toggle & popover trigger
  - **Zone Picker pill** (active device icon + name + synced output mode label: `WASAPI Exclusive`, `WASAPI Shared`, `ASIO`, `CoreAudio Hog`, `ALSA Exclusive`; opens Zone list, **Multi-Room Grouping**, and **Zone Transfer**)
  - **Volume Popover** (volume slider, mute, hardware/DSP/fixed mode indicator, sleep timer, quick Volume Leveling & Crossfade toggles)

---

## 4. Core Screens & Behavioral Specification

### 4.1 Album View
- Dynamic cover-tinted hero header with high-resolution artwork, plus a simplified **scroll-pinned album header** that appears when the track list overflows past the hero (opaque tinted 42 px thumbnail, album title, clickable artist link, responsive quick playback controls, and back-to-top button; blocks click-through while preserving wheel scrolling over the bar).
- Metadata strip: Primary artist(s), Release Date & Original Release Date, styled format/quality badges (`Hi-Res`, `MIX`, `DSD`, `PCM`, lossless/lossy, e.g. `FLAC 24/192`, `DSD128`) and track bitrate display, **Dynamic Range** badge (e.g., `DR12`), total duration & track count, source indicator.
- Split **`Play Now`** button honoring user Play Actions (Play Now, Play Next, Queue, Start Radio, Shuffle).
- Action row: Favorite, Listen Later, Add to Playlist, Add Tag, Identify/Edit Album, `...` menu.
- Tabs:
  - **Tracks:** Multi-disc grouping + **Classical Work / Movement hierarchy** showing inline composer/performer credits, duration, favorite/ban, pick indicator, and play counts.
  - **Credits:** Every contributor grouped by role (Primary Artists, Performers, Production, Engineering, Mastering, Songwriting) — every name is hyperlinked.
  - **Versions:** Deduplicated local editions/formats (e.g., CD 16/44.1, Hi-Res 24/96, DSD64) with **Primary Version** toggle.
  - **Review / Liner Notes / PDF Booklet:** Editorial text and embedded/sidecar PDF viewer link.

### 4.2 Artist & Composer View
- Hero banner artwork + circular/portrait photo, active years, origin/country, expandable biography.
- Tabs:
  - **Overview:** Top Tracks, Main Albums, Appears On, Similar / Influenced By / Influences.
  - **Discography:** Grouped by Main Albums, Singles & EPs, Live, Compilations, Appearances — includes inline **Focus** filter bar.
  - **Compositions:** Abstract works authored by this composer/artist with performance counts.
  - **Credits:** Cross-linked producer, engineer, mixing, and session musician appearances across the entire library.

### 4.3 Composition (Work) View
- Divorces abstract musical works (e.g., *Symphony No. 9 in D minor, Op. 125*) from physical files.
- Displays Composer, Period, Form, Key, Catalog ID (e.g., BWV, K., Op.), and Composition Date.
- Lists every recorded **Performance** in the library grouped by Conductor, Ensemble, Soloists, Recording Year, Venue, and Album source.
- Supports sorting/filtering performances by year, ensemble, format, or dynamic range.

### 4.4 Focus (Faceted Filter System)
- Non-modal, expandable filter bar available across `Albums`, `Tracks`, `Artists`, `Composers`, `Compositions`, and Artist `Discography`.
- Available Facets:
  - *Format / Sample Rate / Bit Depth / Channel Count*
  - *Dynamic Range (`DR`)*
  - *Release Date histogram* & *Date Added*
  - *Genre & Sub-genre hierarchy*
  - *Record Label*
  - *Performer / Credit / Role*
  - *Composer*
  - *Storage Location (Watched Folder)*
  - *Tags*
  - *Played / Unplayed / Play Count*
  - *Favorites / Banned*
  - *Duplicates / Unidentified*
- Interaction:
  - Clicking a facet chip **Includes** it (accent highlight).
  - Clicking a selected chip again **Excludes / Negates** it (negated badge).
  - Clicking a third time clears the facet.
  - Supports boolean `AND` / `OR` combination semantics.
  - Active Focus state can be saved directly to **Bookmarks** or converted into a **Smart Playlist**.

### 4.5 Now Playing & Display Mode
- Full-window immersive view featuring a centered/full-bleed stage with switchable modes:
  - *Artist Photo*
  - *Album Art*
  - *Time-Synced / Static Lyrics* (auto-scrolling synced LRC with click-to-seek)
  - *Artist Biography*
  - *Album Review*
  - *Credits*
  - *Large Waveform*
- **Display Mode:** Clean, high-contrast 10-foot UI optimized for secondary monitors/TVs showing artwork, track metadata, progress waveform, and live synced lyrics.

### 4.6 Queue, Play Across Albums & Local Radio
- Split/overlay panel showing the active Zone's playback queue.
- Past played tracks appear muted above the current track; upcoming tracks support **drag-and-drop reordering**, remove, play-now jump, and save-queue-as-playlist.
- Header controls: Clear Upcoming, Shuffle, Repeat (Off / All / One), **Play Across Albums**, **Local Radio**, Sleep Timer.
- **Play Across Albums** (also in the Albums view header and Settings → Playback & Audio Analysis) lazily queues the next album's primary version (`disc_no`, `track_no`, `title`) in strict Albums view order (`norm_title ASC, id ASC`) as soon as the last track of the current album starts playing. It stops after the final album when Repeat is `Off` and wraps back to album #1 when Repeat is `All`.
- **Mutual Exclusivity:** Only one of **Play Across Albums**, **Local Radio**, or **Shuffle** may be active at a time. Enabling one automatically turns the others off (and `Play Across Albums` suppresses random playback even if a default Play Action is set to `Shuffle`).
- **Local Radio** toggle automatically appends contextually similar tracks from the local library when the manual queue completes.

### 4.7 Signal Path Popover
Transparent, bit-by-bit vertical diagnostic graph mapping:
`Source` → `Decode / 64-bit Float` → `Retrono DSP Stages` → `Volume Leveling` → `Transport` → `Hardware Output`

- Displays real-time **Processing Speed** (e.g., `14.2x` — warning when approaching `< 1.5x`, critical `< 1.0x`).
- Displays live **Clipping Indicator** if any DSP stage exceeds `0 dBFS`.
- Four color-coded quality tiers:

| Color | Tier Name | Meaning |
| :--- | :--- | :--- |
| **Purple** | **Lossless / Bit-Perfect** | Zero alteration from lossless source file to DAC hardware (exclusive/integer/native path). |
| **Blue** | **Enhanced** | Lossless/intentional processing applied (EQ, SRC, Convolution, Crossfeed, Volume Leveling). |
| **Green** | **High Quality** | Lossless source passing through an OS shared mixer or non-bit-perfect format adaptation. |
| **Yellow** | **Low Quality** | Source material itself is lossy (e.g., MP3, AAC, Vorbis, lossy Live Radio). |

### 4.8 Retrono DSP (Precision Audio Control Suite)
Per-zone configurable presets with toggleable enable/disable per stage, drag-reorderable execution pipeline, and an interactive **20 Hz – 20 kHz logarithmic frequency-response plotter**.

1. **Headroom Management:** Digital attenuation (`0` to `-30 dB`) with optional live peak-clipping indicator LED to prevent inter-sample/DSP clipping.
2. **Sample Rate Conversion (SRC):**
   - Modes: *Disabled*, *Max PCM Rate*, *Max PCM Rate (Power of 2)*, *Custom* per-input-rate matrix.
   - Filters: *Linear Phase* / *Minimum Phase*; *Smooth* / *Precise* / *Steep*.
   - DSD↔PCM conversion & Sigma-Delta Modulation (SDM) options (DSD64–DSD512 where supported).
3. **Parametric EQ:**
   - Unlimited bands per preset.
   - Filter types: *Bell (Peak)*, *Low Shelf*, *High Shelf*, *Low Pass*, *High Pass*, *Band Pass*, *Band Stop (Notch)*, *All-Pass*.
   - Interactive draggable nodes (frequency, gain, Q) + per-channel Left/Right independent editing + A/B compare toggle.
4. **OPRA Headphone EQ:**
   - Built-in searchable browser backed by the open **`opra-project/OPRA`** catalog (CC-BY-SA 4.0).
   - One-click application of community/measured profiles (e.g., oratory1990, AutoEQ, Crinacle) with full tweakability after loading.
5. **Convolution:**
   - Load mono, stereo, or true-stereo (4-channel matrix) `.wav` impulse response (IR) files and REW `.cfg`/`.zip` multi-rate filter packs.
   - Automatic rate matching / resampling when IR sample rate differs from stream rate.
6. **Speaker Setup:**
   - Per-channel distance / delay alignment (ms, cm, or inches), gain trim (dB), polarity invert (`0°`/`180°`), and L/R channel swap.
7. **Crossfeed:**
   - Headphone speaker-simulation algorithms: *BS2B*, *Chu Moy*, *Jan Meier*, and *Custom* (cutoff Hz + feed level dB).
8. **Procedural EQ:**
   - Arbitrary node/chain processor supporting: *Mix*, *Mute*, *Delay*, *Parametric EQ*, *Invert Phase*, *Crossover*, and custom multi-channel routing/bi-amping.

### 4.9 Audio Analysis
Runs automatically in the background (configurable thread count / throttling) and on-demand per album/track:
- **EBU R128 / ITU-R BS.1770-4** integrated track loudness & album loudness (LUFS)
- **True Peak** (dBTP)
- **Dynamic Range (`DR`)** score
- **2048-bin Waveform Peak Envelope** (quantized for compact DB storage & instant GPU seekbar rendering)
- **Leading / Trailing Silence Detection** for tight gapless and smart crossfade transitions

### 4.10 Settings Tabs
*(Account, Sign-In, and Subscription tabs are permanently omitted.)*

| Tab | Contents |
| :--- | :--- |
| **General** | Theme (`Dark` / `Light` / `System`), UI scale factor, language, article sorting rules (ignore "The", "A", "An"), default landing view, **Database Backup & Restore** (**Create Backup**, **Backup to…**, always-visible **Restore from Backup…** file picker with inline confirmation, startup-detected **Restore Latest**, and portable-folder migration tip). |
| **Local Profiles** | Create, switch, inline rename, and two-step confirmed delete (cannot delete the last remaining profile), with per-profile history, playlists, smart playlists, Listen Later, theme/sidebar preferences, DSP config, crossfade, volume leveling, default play actions, playback mode (Play Across Albums / Local Radio / Shuffle), repeat mode, and keyboard shortcuts. |
| **Storage** | Watched folders (local drives, mounted NAS shares), recursive ignore patterns, manual rescan, live filesystem watcher status, broken/missing file report. |
| **Audio** | List of local & network endpoints (enable/disable, rename, icon). On Windows, select between **WASAPI (Exclusive / Shared)** and **ASIO** endpoints with backend badges. Per-device **Device Setup**: Exclusive Mode / Hog Mode, Volume Mode (*Device/Hardware*, *DSP*, *Fixed*), Max Sample Rate & Bit Depth, **ASIO Control Panel** launcher & buffer size configuration, **DSD Playback Strategy** (*Native ASIO/ALSA DSD*, *DoP v1.1*, *Convert to PCM*), Resync Delay (`0–5000 ms`), Channel Layout, Clock Priority for Multi-Room. |
| **Library** | Tag vs. online metadata priority per field (Title, Artist, Genre, Artwork, Credits, Dates), background analysis throttling (*Off* / *Throttled* / *Fast*), **Library Cleanup** (purge deleted/orphaned entries), import defaults. |
| **Play Actions** | Configure default single-click and menu behavior for Albums, Tracks, Artists, Composers, and Playlists (*Play Now*, *Play Next*, *Add to Queue*, *Shuffle*, *Start Radio*, *Prompt*). |
| **Extensions** | Local WebSocket/REST control API toggle, paired local apps/integrations, OS media key integration (SMTC / MediaPlayer / MPRIS2). |
| **Setup & Network** | Mode selection (*Embedded Local Core* vs. *Connect to Remote `retrono-server`*), network discovery, SlimProto & WebSocket JSON-RPC controls, endpoint refresh, metadata provider toggles (MusicBrainz, Cover Art Archive, Wikipedia, LRCLIB, Radio Browser, OPRA). |
| **Keyboard Shortcuts** | Searchable reference and remappable keybindings table. |
| **About Retrono** | Version (`v0.1.5-alpha`), Apache-2.0 license, repository link, distribution mode (Portable vs. Installed), Trademark Notice (including Steinberg ASIO), Audio Hardware & Hearing Safety disclaimer, and Open-Source / MPL-2.0 / CC BY-SA 4.0 notices. |

### 4.11 Default Keyboard Shortcuts
| Action | Windows / Linux | macOS |
| :--- | :--- | :--- |
| Play / Pause | `Space` | `Space` |
| Next / Previous Track | `Ctrl+Right` / `Ctrl+Left` *(media keys)* | `Cmd+Right` / `Cmd+Left` *(media keys)* |
| Global Search | `Ctrl+F` | `Cmd+F` |
| Filter Current View | `/` | `/` |
| Toggle Queue | `Ctrl+E` | `Cmd+E` |
| Toggle Now Playing | `Ctrl+P` | `Cmd+P` |
| Navigate Back / Forward | `Alt+Left` / `Alt+Right` | `Cmd+[` / `Cmd+]` |
| Volume Up / Down | `Ctrl+Up` / `Ctrl+Down` | `Cmd+Up` / `Cmd+Down` |
| Mute / Unmute | `Ctrl+M` | `Cmd+M` |
| Toggle Sidebar | `Ctrl+B` | `Cmd+B` |
| Open Signal Path | `Ctrl+Shift+S` | `Cmd+Shift+S` |
| Open Settings | `Ctrl+,` | `Cmd+,` |

---

## 5. Visual Design Language

### 5.1 Color Tokens
| Token | Dark Theme (Default) | Light Theme | Usage |
| :--- | :--- | :--- | :--- |
| `bg.base` | `#141519` | `#F6F7F9` | Primary window canvas |
| `bg.sidebar` | `#1C1E24` | `#EFEFF2` | Sidebar & secondary chrome |
| `bg.surface` | `#252830` | `#FFFFFF` | Cards, popovers, dialogs, inputs |
| `bg.hover` | `#2E323D` | `#E6E8EE` | List row & control hover state |
| `border.subtle` | `#2C303A` | `#DCE0E8` | Dividers, panel edges |
| `border.popover` | `#3F4554` | `#C0C6D4` | Popover and menu borders |
| `text.primary` | `#F2F3F5` | `#16181D` | Titles, active items |
| `text.secondary` | `#A4ACB9` | `#525866` | Credits, metadata labels (WCAG AA) |
| `accent.primary` | `#6355E0` | `#5B4FE9` | Focus chips, active nav, playhead |
| `accent.text` | `#A79BFF` | `#4F46E5` | Links and accented inline text (WCAG AA) |
| `focus.ring` | `#9E91FF` | `#4338CA` | Keyboard focus indicator ring |
| `signal.lossless` | `#B36BFF` | `#8E3CF0` | Signal Path: Purple (Bit-Perfect) |
| `signal.enhanced` | `#3B9EFF` | `#1B7CE0` | Signal Path: Blue (Enhanced/DSP) |
| `signal.high` | `#38C976` | `#1EA357` | Signal Path: Green (High Quality) |
| `signal.low` | `#F5B73B` | `#D4920E` | Signal Path: Yellow (Low Quality) |
| `error.bg` / `error.text` | `#C92A38` / `#FF7A85` | `#C81E2E` / `#B91C2B` | Errors, warnings, and DSP headroom clipping LED |

> Styled format/quality badge tokens (`badge.hires`, `badge.mix`, `badge.dsd`, `badge.pcm`, `badge.lossless`) each define harmonized `bg`, `border`, and `text` triplets for Dark and Light themes in `crates/retrono-ui/src/theme.rs`.

### 5.2 Typography
- Editorial sans-serif hierarchy (`Inter` or `Plus Jakarta Sans`) paired with clean system fallbacks.
- Strict **`tabular-nums`** (`font-feature-settings: "tnum"`) enforced on track indices, elapsed/remaining durations, sample rates (`24/192`), `DR` badges, LUFS readouts, EQ frequencies, and dB sliders.
- Support instant live switching between **Dark**, **Light**, and **System** theme modes without restarting the app.
