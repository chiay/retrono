# Retrono

An open-source, free, local-first audiophile music player and media library written in **Rust** and **GPUI** for **Windows**, **macOS**, and **Linux** — with zero sign-in, zero subscription, and zero telemetry.

## Highlights

- **Bit-Perfect Audio Playback** — Direct OS exclusive backends (`wasapi` Exclusive & Shared + pure-Rust COM `ASIO` on Windows, CoreAudio Hog/Integer on macOS, ALSA `hw:` / PipeWire on Linux), `symphonia` + pure-Rust DSF/DFF/DoP (+ optional `ffmpeg` fallback), lock-free ring buffers, and gapless playback.
- **Transparent Signal Path** — Color-coded bit-by-bit pipeline view (`Lossless`, `Enhanced`, `High Quality`, `Low Quality`) with live processing speed and clipping indicators.
- **Retrono DSP (64-bit `f64`)** — Per-zone Headroom Management, Sample Rate Conversion (`rubato`), Parametric EQ, **OPRA** headphone profiles, partitioned FFT Convolution (`realfft`), Speaker Setup, Crossfeed, and Procedural EQ.
- **Entity-Graph Library & Classical Modeling** — Embedded SQLite (`rusqlite` + `WAL` + `FTS5` + `sqlite-vec`), hyperlinked contributor Credits, classical Works/Performances grouping, and **Focus** faceted filtering with Bookmarks & Smart Playlists.
- **Offline Discovery (`Local Radio`)** — Hybrid metadata-graph scoring and `bliss-audio` acoustic similarity vectors stored in `sqlite-vec`, plus optional MusicBrainz, Cover Art Archive, Wikipedia/Wikidata, LRCLIB, Radio Browser, and AcoustID (`rusty-chromaprint`) enrichers.
- **Multi-Room & Network Audio** — Dual-protocol transport via **ORAT** (*Open Retrono Audio Transport*) for `retrono-bridge`/remote UI and built-in **SlimProto (Squeezelite)** compatibility for existing audiophile streamers.

## Milestone Progress

- [x] **M0: Foundation & CI** — Cargo workspace (9 crates, 3 binaries), core trait seams, `gpui-kit` desktop shell with Dark/Light themes, and GitHub Actions CI matrix.
- [x] **M1: Bit-Perfect Playback & Signal Path** ([#1](https://github.com/chiay/retrono/issues/1)) — `symphonia` + DSF/DFF/DoP decoders, lock-free pipeline, exclusive OS backends, Signal Path UI.
- [x] **M2: Library Engine & Core Browsing UI** ([#2](https://github.com/chiay/retrono/issues/2)) — SQLite/FTS5/`sqlite-vec` schema, `lofty` + `notify` scanner, artwork cache, virtualized views, global search.
- [x] **M3: Audio Analysis, Waveforms & Queue** ([#3](https://github.com/chiay/retrono/issues/3)) — `ebur128` + pure-Rust 23D acoustic vectors (`rustfft`), GPU waveform seekbar, Queue, Now Playing, Display Mode, profiles, OS media keys (`souvlaki`).
- [x] **M4: Retrono DSP Suite, OPRA & Windows ASIO** ([#4](https://github.com/chiay/retrono/issues/4)) — 64-bit `f64` DSP stages (`arc-swap`), interactive GPU EQ plotter, OPRA catalog sync, partitioned FFT convolution (`realfft`), `rubato` SRC, TPDF dither, live processing speed, and pure-Rust COM Windows ASIO backend (`azo`, PCM + Native DSD/DoP).
- [ ] **M5: Graph Metadata, Classical & Focus** ([#5](https://github.com/chiay/retrono/issues/5)) — Open metadata enrichers, Credits, Compositions/Performances, Focus filters, Smart Playlists, Local Radio.
- [ ] **M6: Multi-Room & Network Protocols** ([#6](https://github.com/chiay/retrono/issues/6)) — ORAT, SlimProto server, `retrono-server` / `retrono-bridge`, Zone Grouping & Transfer, WebSocket JSON-RPC API.
- [ ] **M7: Polish, Packaging & Release** ([#7](https://github.com/chiay/retrono/issues/7)) — Backups/restore, tag editor, keybindings, Windows/macOS/Linux installers, QA pass.

## Workspace Layout

```text
retrono/
├── crates/
│   ├── retrono-core/        # Domain types, routes, events, and subsystem traits
│   ├── retrono-db/          # SQLite (WAL + FTS5 + sqlite-vec) storage layer
│   ├── retrono-audio/       # Decoders, real-time pipeline, OS output backends
│   ├── retrono-dsp/         # 64-bit f64 DSP stages and chain
│   ├── retrono-library/     # Scanner, watcher, analysis, classical parser
│   ├── retrono-metadata/    # Optional open metadata enrichers
│   ├── retrono-transport/   # ORAT and SlimProto network audio protocols
│   ├── retrono-server/      # Embedded/headless core runtime (tokio + flume bridge)
│   └── retrono-ui/          # GPUI desktop client (gpui-kit + custom canvas views)
├── apps/
│   ├── retrono/             # Unified desktop app
│   ├── retrono-server/      # Headless core daemon
│   └── retrono-bridge/      # Lightweight network endpoint daemon
└── docs/
    ├── SPEC.md              # Product & UX specification
    ├── ARCHITECTURE.md      # Technical architecture & subsystem decisions
    └── ROADMAP.md           # Phased milestones & exit criteria
```

## Documentation

- [Product & UX Specification](docs/SPEC.md)
- [Technical Architecture](docs/ARCHITECTURE.md)
- [Phased Roadmap](docs/ROADMAP.md)
- [Build & Optional Tools Guide](docs/TOOLS.md)
- [Development Tools (Install & Uninstall Guide)](docs/DEV_TOOLS.md)

## Building & Running

### Prerequisites
- Rust `1.100+` (`rust-toolchain.toml` pins `1.101.0`, required by `gpui-macros v0.3.0`).
- For milestone-specific, optional-feature, and packaging tools (with install & uninstall guides), see [docs/DEV_TOOLS.md](docs/DEV_TOOLS.md).
- **Linux system packages** (Debian/Ubuntu):
  ```bash
  sudo apt-get install -y \
    libasound2-dev libxkbcommon-dev libxkbcommon-x11-dev \
    libxcb1-dev libwayland-dev libfontconfig1-dev libvulkan-dev pkg-config
  ```

### Commands
```bash
# Run desktop app (zero sign-in, unified local mode)
cargo run -p retrono

# Run headless server / bridge stubs
cargo run -p retrono-server-app
cargo run -p retrono-bridge

# Test & build the full workspace
cargo test --workspace
cargo build --workspace
```

## License

Licensed under the [Apache-2.0](Cargo.toml) license.
