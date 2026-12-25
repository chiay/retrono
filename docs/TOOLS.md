# Retrono — Build & Optional Tools Guide

This document lists the core, milestone-specific, packaging, and optional feature-gated tools used to build, test, and package **Retrono** on **Windows**, **macOS**, and **Linux**, along with **installation**, **verification**, and **uninstallation** instructions.

---

## Overview

| Tool | Milestone / Scope | Purpose | Requirement |
| :--- | :--- | :--- | :--- |
| **Rust (`rustup` + `1.101.0`)** | M0+ | Compiler, Cargo, Clippy, Rustfmt (pinned in `rust-toolchain.toml`) | Required |
| **Visual Studio Build Tools** | M0+ (Windows) | MSVC linker/compiler & Windows SDK | Required (Windows) |
| **Xcode Command Line Tools** | M0+ (macOS) | Apple Clang linker/compiler & macOS SDK | Required (macOS) |
| **Linux Dev Libraries** | M0+ (Linux) | ALSA, Wayland, X11, xkbcommon, fontconfig, Vulkan headers | Required (Linux) |
| **LLVM / Clang (`libclang`)** | M3 | FFI binding generation (`bindgen` / `bliss-audio-aubio-sys`) | Recommended (M3) |
| **CMake** | M3 | Building native C sub-dependencies (e.g., `aubio`) | Recommended (M3) |
| **FFmpeg CLI** | M3 | `ebur128` LUFS/True Peak cross-check & audio test fixtures | Recommended (M3) |
| **WiX Toolset + `cargo-wix`** | M7 (Windows) | Building `.msi` installers | Packaging only |
| **NSIS** | M7 (Windows) | Building alternative `.exe` installers | Packaging only |
| **`create-dmg`** | M7 (macOS) | Building universal `.dmg` disk images | Packaging only |
| **`cargo-deb` / `flatpak-builder`** | M7 (Linux) | Building `.deb` and Flatpak packages | Packaging only |
| **FFmpeg Dev Libraries (`vcpkg` / system)** | Optional (`--features ffmpeg`) | `ffmpeg-next` fallback decoder (WavPack, APE, SACD ISO, HLS) | Optional |
| **Windows ASIO Driver (Runtime / Testing)** | M4+ (Windows) | Runtime DAC driver or optional FlexASIO for testing (no Steinberg SDK required; uses pure-Rust `azo` COM crate) | Runtime / Optional |
| **`libpipewire-0.3-dev`** | Optional (`--features pipewire`) | Linux PipeWire output backend | Optional (Linux) |

---

## 1. Core Build Prerequisites (M0+)

### 1.1 Rust Toolchain (`1.101.0`)

`rust-toolchain.toml` pins Rust `1.101.0` (required by `gpui-macros v0.3.0`, which needs `1.100+`).

**Install:**
- **Windows (PowerShell):**
  ```powershell
  winget install -e --id Rustlang.Rustup
  ```
- **macOS / Linux:**
  ```bash
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
  ```
- After restarting your terminal, Cargo automatically installs `1.101.0` on the first build, or install it explicitly:
  ```bash
  rustup toolchain install 1.101.0
  ```

**Verify:**
```bash
rustc --version
rustup toolchain list
```

**Uninstall:**
- Remove only the pinned toolchain:
  ```bash
  rustup toolchain uninstall 1.101.0
  ```
- Remove `rustup` and all Rust toolchains completely:
  ```bash
  rustup self uninstall
  ```

---

### 1.2 Platform C/C++ Build Tools & OS Dev Libraries

#### Windows — Visual Studio Build Tools ("Desktop development with C++")

**Install:**
```powershell
winget install -e --id Microsoft.VisualStudio.2022.BuildTools --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
```
*(Or download Visual Studio Build Tools manually and select the **Desktop development with C++** workload.)*

**Verify:**
```powershell
& "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -property displayName
```

**Uninstall:**
- Open **Visual Studio Installer** → locate Build Tools → **More** → **Uninstall**, or via `winget`:
  ```powershell
  winget uninstall -e --id Microsoft.VisualStudio.2022.BuildTools
  ```
  *(If you installed a newer major version such as Build Tools 2026, remove it from **Visual Studio Installer** or **Settings → Apps → Installed apps**.)*

#### macOS — Xcode Command Line Tools

**Install:**
```bash
xcode-select --install
```

**Verify:**
```bash
xcode-select -p
clang --version
```

**Uninstall:**
```bash
sudo rm -rf /Library/Developer/CommandLineTools
```

#### Linux (Debian / Ubuntu) — Build Tools & System Dev Libraries

**Install:**
```bash
sudo apt-get update
sudo apt-get install -y \
  build-essential \
  libasound2-dev \
  libxkbcommon-dev \
  libxkbcommon-x11-dev \
  libxcb1-dev \
  libwayland-dev \
  libfontconfig1-dev \
  libvulkan-dev \
  pkg-config
```

**Verify:**
```bash
pkg-config --modversion alsa xkbcommon wayland-client fontconfig vulkan
```

**Uninstall:**
```bash
sudo apt-get remove -y \
  libasound2-dev \
  libxkbcommon-dev \
  libxkbcommon-x11-dev \
  libxcb1-dev \
  libwayland-dev \
  libfontconfig1-dev \
  libvulkan-dev \
  pkg-config
sudo apt-get autoremove -y
```
*(Keep `build-essential` if you still compile Rust/C crates on the system.)*

---

## 2. M3 Recommended Tools (Audio Analysis & Verification)

Required when building `bliss-audio` with native `aubio` bindings and verifying `ebur128` LUFS / True Peak output against reference `ffmpeg` measurements (`±0.1 dB` gate in [ROADMAP.md](ROADMAP.md)).

### 2.1 LLVM / Clang (`libclang`)

Used by `bindgen` to generate C FFI bindings.

**Install:**
- **Windows (PowerShell):**
  ```powershell
  winget install -e --id LLVM.LLVM
  ```
  *(Optional — set `LIBCLANG_PATH` if `bindgen` cannot find `libclang.dll` automatically:)*
  ```powershell
  [Environment]::SetEnvironmentVariable("LIBCLANG_PATH", "C:\Program Files\LLVM\bin", "User")
  ```
- **macOS (Homebrew):**
  ```bash
  brew install llvm
  ```
- **Linux (Debian / Ubuntu):**
  ```bash
  sudo apt-get install -y clang libclang-dev
  ```

**Verify:**
```bash
clang --version
```

**Uninstall:**
- **Windows (PowerShell):**
  ```powershell
  winget uninstall -e --id LLVM.LLVM
  [Environment]::SetEnvironmentVariable("LIBCLANG_PATH", $null, "User")
  ```
- **macOS (Homebrew):**
  ```bash
  brew uninstall llvm
  ```
- **Linux (Debian / Ubuntu):**
  ```bash
  sudo apt-get remove -y clang libclang-dev
  sudo apt-get autoremove -y
  ```

---

### 2.2 CMake

Used to build native C sub-dependencies (such as `aubio`) when required by crates.

**Install:**
- **Windows (PowerShell):**
  ```powershell
  winget install -e --id Kitware.CMake
  ```
- **macOS (Homebrew):**
  ```bash
  brew install cmake
  ```
- **Linux (Debian / Ubuntu):**
  ```bash
  sudo apt-get install -y cmake
  ```

**Verify:**
```bash
cmake --version
```

**Uninstall:**
- **Windows (PowerShell):**
  ```powershell
  winget uninstall -e --id Kitware.CMake
  ```
- **macOS (Homebrew):**
  ```bash
  brew uninstall cmake
  ```
- **Linux (Debian / Ubuntu):**
  ```bash
  sudo apt-get remove -y cmake
  sudo apt-get autoremove -y
  ```

---

### 2.3 FFmpeg CLI

Used as a reference CLI tool to verify `ebur128` LUFS / True Peak / Dynamic Range calculations and generate audio test fixtures.

**Install:**
- **Windows (PowerShell):**
  ```powershell
  winget install -e --id Gyan.FFmpeg
  ```
- **macOS (Homebrew):**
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
- **macOS (Homebrew):**
  ```bash
  brew uninstall ffmpeg
  ```
- **Linux (Debian / Ubuntu):**
  ```bash
  sudo apt-get remove -y ffmpeg
  sudo apt-get autoremove -y
  ```

---

## 3. M7 Packaging & Installer Tools

Install these only when building distributable installers.

### 3.1 Windows — WiX Toolset + `cargo-wix` (`.msi`)

**Install (PowerShell):**
```powershell
winget install -e --id WiXToolset.WiXToolset
cargo install cargo-wix
```

**Verify:**
```powershell
cargo wix --version
```

**Uninstall (PowerShell):**
```powershell
cargo uninstall cargo-wix
winget uninstall -e --id WiXToolset.WiXToolset
```

---

### 3.2 Windows — NSIS (Alternative `.exe`)

**Install (PowerShell):**
```powershell
winget install -e --id NSIS.NSIS
```

**Verify:**
```powershell
makensis -VERSION
```

**Uninstall (PowerShell):**
```powershell
winget uninstall -e --id NSIS.NSIS
```

---

### 3.3 macOS — `create-dmg` (`.dmg`)

**Install:**
```bash
brew install create-dmg
```

**Verify:**
```bash
create-dmg --version
```

**Uninstall:**
```bash
brew uninstall create-dmg
```

---

### 3.4 Linux — `cargo-deb` (`.deb`) & `flatpak-builder` (Flatpak)

**Install:**
```bash
cargo install cargo-deb
sudo apt-get install -y flatpak-builder
```

**Verify:**
```bash
cargo deb --version
flatpak-builder --version
```

**Uninstall:**
```bash
cargo uninstall cargo-deb
sudo apt-get remove -y flatpak-builder
sudo apt-get autoremove -y
```

---

## 4. Optional Feature-Gated Tools

Default builds are pure Rust (plus the OS core libraries above) and **do not** require any tool in this section.

### 4.1 `--features ffmpeg` (`ffmpeg-next` Fallback Decoder)

Needed only if you enable the optional `ffmpeg` fallback decoder for WavPack, APE, SACD ISO, or HLS streams.

#### Windows (`vcpkg`)

**Install (PowerShell):**
```powershell
git clone https://github.com/microsoft/vcpkg.git C:\vcpkg
C:\vcpkg\bootstrap-vcpkg.bat
C:\vcpkg\vcpkg.exe install ffmpeg:x64-windows
[Environment]::SetEnvironmentVariable("VCPKG_ROOT", "C:\vcpkg", "User")
[Environment]::SetEnvironmentVariable("FFMPEG_DIR", "C:\vcpkg\installed\x64-windows", "User")
```

**Verify:**
```powershell
C:\vcpkg\vcpkg.exe list ffmpeg
```

**Uninstall (PowerShell):**
```powershell
[Environment]::SetEnvironmentVariable("FFMPEG_DIR", $null, "User")
[Environment]::SetEnvironmentVariable("VCPKG_ROOT", $null, "User")
Remove-Item -Recurse -Force C:\vcpkg
```

#### macOS (Homebrew)

**Install:**
```bash
brew install ffmpeg pkg-config
```

**Uninstall:**
```bash
brew uninstall ffmpeg pkg-config
```

#### Linux (Debian / Ubuntu)

**Install:**
```bash
sudo apt-get install -y \
  libavcodec-dev \
  libavformat-dev \
  libavutil-dev \
  libavfilter-dev \
  libavdevice-dev \
  pkg-config
```

**Uninstall:**
```bash
sudo apt-get remove -y \
  libavcodec-dev \
  libavformat-dev \
  libavutil-dev \
  libavfilter-dev \
  libavdevice-dev
sudo apt-get autoremove -y
```

---

### 4.2 Windows ASIO Driver (Runtime / Testing, No SDK Required)

Retrono uses the pure-Rust, MIT-licensed **`azo`** crate to talk directly to Windows ASIO driver COM interfaces. **No Steinberg ASIO SDK download, `CPAL_ASIO_DIR`, or `--features asio` build flag is required.**

At runtime on Windows, install your DAC manufacturer's ASIO driver. If you do not have ASIO hardware and want to test/verify the ASIO backend locally, you can optionally install **FlexASIO**:

**Install (optional virtual driver for testing):**
- Download the latest installer from the `dechamps/FlexASIO` GitHub releases page (or check `winget search FlexASIO`).

**Uninstall:**
- Remove **FlexASIO** via Windows **Settings → Apps → Installed apps** (or `winget uninstall FlexASIO`).

---

### 4.3 `--features pipewire` (Linux PipeWire Backend)

**Install (Debian / Ubuntu):**
```bash
sudo apt-get install -y libpipewire-0.3-dev
```

**Verify:**
```bash
pkg-config --modversion libpipewire-0.3
```

**Uninstall (Debian / Ubuntu):**
```bash
sudo apt-get remove -y libpipewire-0.3-dev
sudo apt-get autoremove -y
```

---

## 5. Platform Notes

- **Refreshing `PATH` on Windows:** After running `winget install`, `winget uninstall`, or `[Environment]::SetEnvironmentVariable(...)`, open a new PowerShell window (or restart your IDE/editor) so updated environment variables take effect.
- **Cygwin / MSYS2 on Windows `PATH`:** If `C:\cygwin64\bin` or MSYS2's `bin` directory appears on your Windows `PATH`, its `pkg-config` or `link.exe` can interfere with MSVC or `vcpkg` builds when compiling optional C-FFI features. Cargo automatically prefers Visual Studio's MSVC linker for default builds, so no change is needed unless an optional C build script picks up Cygwin's `pkg-config`.
