# Third-Party Licenses

Retrono itself is licensed under the **Apache License, Version 2.0** ([LICENSE](LICENSE)).

## Dependency License Policy

Retrono enforces its dependency license policy in CI via `cargo-deny` ([deny.toml](deny.toml)):

- **Allowed permissive licenses:** `Apache-2.0`, `Apache-2.0 WITH LLVM-exception`, `MIT`, `BSD-2-Clause`, `BSD-3-Clause`, `ISC`, `Zlib`, `BSL-1.0`, `0BSD`, `Unlicense`, `CC0-1.0`, `MIT-0`, `Unicode-3.0`, `Unicode-DFS-2016`, `CDLA-Permissive-2.0`, `NCSA`.
- **Allowed weak file-level copyleft:** `MPL-2.0` (compatible with Apache-2.0 executables; source modifications to MPL-2.0 files must remain under MPL-2.0).
- **Disallowed:** GPL-only, AGPL, and LGPL-only dependencies.

## MPL-2.0 Dependencies

| Crate | Version | Role | Upstream / License |
| :--- | :--- | :--- | :--- |
| `symphonia` (and `symphonia-*` subcrates: `bundle-flac`, `bundle-mp3`, `codec-adpcm`, `codec-alac`, `codec-pcm`, `codec-vorbis`, `common`, `core`, `format-caf`, `format-isomp4`, `format-mkv`, `format-ogg`, `format-riff`, `metadata`; optional `codec-aac` behind `--features aac`) | `0.6.1` | Audio container demuxing & decoding | [MPL-2.0](https://mozilla.org/MPL/2.0/) · [pdeljanov/Symphonia](https://github.com/pdeljanov/Symphonia) |
| `dwrote` | `0.11.5` | DirectWrite bindings (Windows transitive dep) | [MPL-2.0](https://mozilla.org/MPL/2.0/) · [servo/dwrote-rs](https://github.com/servo/dwrote-rs) |
| `option-ext` | `0.2.0` | `Option` helper (transitive dep of `dirs`) | [MPL-2.0](https://mozilla.org/MPL/2.0/) · [soc/option-ext](https://github.com/soc/option-ext) |
| `cbindgen` | `0.28.0` / `0.29.4` | Build-time dependency only (not linked into binaries) | [MPL-2.0](https://mozilla.org/MPL/2.0/) · [mozilla/cbindgen](https://github.com/mozilla/cbindgen) |

Unmodified source code for all MPL-2.0 crates is distributed via [crates.io](https://crates.io/) and the upstream repositories listed above.

## Notable Non-MIT / Apache-Only Dependencies

| Crate | Version | License Expression | Notes |
| :--- | :--- | :--- | :--- |
| `webpki-roots` | `1.0.12` | `CDLA-Permissive-2.0` | Mozilla root certificates for `rustls` |
| `ring` | `0.17.14` | `Apache-2.0 AND ISC` | Cryptography backend for `rustls` |
| `encoding_rs` | `0.8.44` | `(Apache-2.0 OR MIT) AND BSD-3-Clause` | Character encoding conversion |
| `unicode-ident` | `1.0.27` | `(MIT OR Apache-2.0) AND Unicode-3.0` | Procedural macro identifier tables |
| `moxcms` | `0.8.2` | `BSD-3-Clause OR Apache-2.0` | Color management |
| `pxfm` | `0.2.3` | `BSD-3-Clause OR Apache-2.0` | Math helpers for `moxcms` |
| `audio-codec-algorithms` | `0.8.1` | `0BSD OR Apache-2.0` | Audio codec helpers |
| `self_cell` | `1.3.0` | `Apache-2.0 OR GPL-2.0-only` | Consumed strictly under **Apache-2.0** |
| `r-efi` | `5.3.0` / `7.2.0` | `MIT OR Apache-2.0 OR LGPL-2.1-or-later` | Consumed strictly under **MIT OR Apache-2.0** |

The full transitive graph is audited automatically by `cargo-deny check licenses` on every CI run. To inspect the complete list locally:

```bash
cargo metadata --format-version 1
```

## Optional Runtime-Fetched External Data & Services

Retrono ships offline-first with zero required cloud accounts. When enabled by the user, optional metadata and EQ catalogs are fetched from these third-party sources:

| Service / Dataset | License | Source |
| :--- | :--- | :--- |
| **OPRA** (Open Profiles for Revealing Audio) | **CC BY-SA 4.0** ([text](https://creativecommons.org/licenses/by-sa/4.0/)) | [github.com/opra-project/OPRA](https://github.com/opra-project/OPRA) |
| **Wikipedia** (artist biography summaries) | **CC BY-SA 4.0** ([text](https://creativecommons.org/licenses/by-sa/4.0/)) | [www.wikipedia.org](https://www.wikipedia.org/) |
| **MusicBrainz** (recording credits & release IDs) | CC0 (core data) / community terms | [musicbrainz.org](https://musicbrainz.org/) |
| **Cover Art Archive** | Individual cover rights / community terms | [coverartarchive.org](https://coverartarchive.org/) |
| **LRCLIB** (time-synced lyrics) | Community API / user-submitted lyrics | [lrclib.net](https://lrclib.net/) |
| **Radio Browser** (internet radio directory) | Public domain / community API | [www.radio-browser.info](https://www.radio-browser.info/) |
| **AcoustID / Chromaprint** | Open API (`rusty-chromaprint` is MIT) | [acoustid.org](https://acoustid.org/) |

Bundled offline starter headphone EQ curves live separately from Apache-2.0 Rust source code in [`crates/retrono-dsp/data/starter_eq_profiles.json`](crates/retrono-dsp/data/starter_eq_profiles.json).

## Codec Patents

Default builds enable royalty-free `symphonia` codecs only (FLAC, ALAC, WAV, AIFF, PCM, ADPCM, MP1/MP2/MP3, Ogg Vorbis) plus pure-Rust DSF/DFF/DoP. Patent-encumbered **AAC** decoding is disabled by default and opt-in at compile time via `--features aac`.

## Trademarks

ASIO is a trademark of Steinberg Media Technologies GmbH. Retrono uses the clean-room, MIT-licensed `azo` crate without incorporating the Steinberg ASIO SDK.
