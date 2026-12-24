# Retrono — Agent Instructions

Open-source, free, local-first audiophile music player and media library built in **Rust** and **GPUI** (`gpui-kit`) for **Windows**, **macOS**, and **Linux** (zero sign-in, zero subscription, zero telemetry).

## Key References
- [README.md](README.md) — Overview, build commands, milestone checklist (keep updated at every milestone)
- [docs/SPEC.md](docs/SPEC.md) — Product & UX specification, Signal Path tiers, color tokens, shortcuts
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — Workspace layout, real-time audio rules, DSP, DB, ORAT/SlimProto, GPUI
- [docs/ROADMAP.md](docs/ROADMAP.md) — Phased milestones (`M0`–`M7`) & exit criteria (GitHub issues `#1`–`#7`)

## Strict Rules
1. **No trademarked names:** Never introduce proprietary third-party product/protocol names or identifiers (including in code, comments, crate names, commits, docs, or issue text). Use **Retrono**, **ORAT**, **Retrono DSP**, and **Local Radio**.
2. **CodeGraph first:** When `.codegraph/` exists at the repo root, call `codegraph_explore` before grep/find/file reads to locate symbols and call paths.
3. **Update `README.md` every milestone:** Mark completed milestones and keep issue links (`#1`–`#7`) and build instructions accurate.
4. **Minimal code & minimal comments:** Write the smallest clean, idiomatic Rust that fulfills requirements. No speculative abstractions, wrappers, or boilerplate. Add concise comments *only* for non-obvious invariants (real-time callback safety, `unsafe` OS/COM/FFI blocks, DSP math derivations, binary wire formats).
5. **Local-first & zero auth:** Never add sign-in, license checks, telemetry, or mandatory cloud dependencies. Offline mode must remain 100% functional.

## Modularity & Crate Boundaries
Keep each subsystem behind its explicit trait seam in `retrono-core`:
`AudioDecoder`, `OutputBackend`, `DspStage`, `LibraryStore`, `MetadataProvider`, `NetworkTransport`.

Dependency direction:
- `retrono-core` — zero I/O, DB, or UI dependencies
- `retrono-dsp` — `retrono-core` + pure math/FFT/SRC crates only
- `retrono-audio` — `retrono-core`, `retrono-dsp`
- `retrono-db` — `retrono-core` + `rusqlite` (`bundled`, `FTS5`, `sqlite-vec`)
- `retrono-library`, `retrono-metadata` — `retrono-core`, `retrono-db`
- `retrono-transport` — `retrono-core`, `retrono-audio`
- `retrono-server` — orchestrates all backend crates; isolates `tokio`
- `retrono-ui` — `gpui-kit`, `retrono-core`, `retrono-server`; talks to Core strictly via `flume`

## Hard Technical Invariants
- **Real-time audio callback:** Zero heap allocations, zero mutexes/locks, zero I/O, zero logging/panicking. Use `rtrb` SPSC ring buffers and `arc-swap` for live DSP coefficient updates.
- **Direct OS audio backends (no `cpal` primary):** Use `wasapi` Exclusive (+ optional `asio`), `coreaudio-rs` Hog/Integer, and `alsa` `hw:` / `pipewire-rs`.
- **Decoding:** Default to `symphonia` + pure-Rust DSF/DFF/DoP v1.1; keep `ffmpeg` strictly feature-gated (`--features ffmpeg`).
- **Database:** `rusqlite` (`bundled`) with `WAL`, `mmap`, `FTS5`, and `sqlite-vec`; route writes through a dedicated serialized batched writer thread so UI reads never hit `SQLITE_BUSY`.
- **Network transport:** Dual-protocol **ORAT** (native clock-slave endpoint protocol) + built-in **SlimProto** (Squeezelite server).
- **GPUI (`gpui-kit`):** Depend on `gpui-kit` alone (do not add `gpui`/`gpui-component` separately). Call `gpui_kit::init(cx)` before opening windows, and always `.detach_and_log_err(cx)` on `gpui_kit::open_window(...)` (which already wraps views in `base::Root`). Never leak `tokio` into GPUI views — bridge via `flume`.

## Toolchain, Verification & Git
- **Toolchain:** `rust-toolchain.toml` pins `1.101.0` (MSRV `1.100`, Edition `2024`, Resolver `3`; required by `gpui-macros v0.3.0`).
- **Verify changes:**
  ```bash
  cargo test --workspace
  cargo build --workspace
  ```
- **Git:** Repo uses `object-format=sha256` on branch `main` (`origin`: `https://github.com/chiay/retrono.git`). Keep `/target` and `.codegraph/` ignored. Keep commits clean and focused with zero compiler errors/warnings.
- **Shell (Windows):** Use PowerShell syntax (no `&&`/`||` chaining or POSIX tools).
