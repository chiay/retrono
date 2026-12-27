# Retrono — Development Tools Guide

Installation, verification, and uninstallation guide for all core, milestone-specific, optional-feature, and packaging tools referenced in Retrono's architecture and roadmap.

> **PowerShell note:** Windows commands below are written for **Windows PowerShell 5.1+**. Run each command on its own line (or separated by `;`). After installing tools via `winget`, open a new terminal so `PATH` refreshes.

---

## Overview

| Tool | Milestone / Feature | Status | Purpose |
| :--- | :--- | :--- | :--- |
| **Rust (`rustup` + `1.101.0`)** | M0+ | Required | Compiles workspace (`rust-toolchain.toml` pins `1.101.0`, required by `gpui-macros v0.3.0`). |
| **MSVC Build Tools / Xcode CLT / Linux dev packages** | M0+ | Required | Native C linker, OS audio headers, and GPU/windowing libraries. |
| **cargo-deny** | CI / Hygiene | Recommended | Enforces dependency license policy against `deny.toml` (`cargo deny check licenses`). |
| **LLVM / Clang (`libclang`)** | Optional / Linux CI | Optional | Needed by `bindgen` for optional C-FFI `-sys` crates (e.g., `--features pipewire`, `--features ffmpeg`). *Note: M3 audio analysis (`ebur128` + `rustfft`) is 100% pure Rust and does not require LLVM/Clang.* |
| **CMake** | Optional / Linux CI | Optional | Needed only when building native C sub-dependencies for optional features or Linux CI. *Note: M3 audio analysis does not require CMake.* |
| **FFmpeg (CLI)** | M3 | Recommended | Cross-checks `ebur128` LUFS/True Peak values (`±0.1 dB` gate) and generates test fixtures. |
| **FFmpeg Dev Libraries (`vcpkg` / system dev)** | `--features ffmpeg` | Optional | Enables `ffmpeg-next` fallback decoder (`WavPack`, `APE`, `SACD ISO`, WMA, AC3/DTS, HLS). |
| **Windows ASIO Driver (Runtime / Testing)** | M4+ (Windows) | Optional | Runtime only (e.g., DAC vendor driver or **FlexASIO** for local testing). No Steinberg ASIO SDK or `--features asio` flag is required (`azo` talks to COM directly). |
| **PipeWire Dev Headers** | `--features pipewire` (Linux) | Optional | Enables `pipewire-rs` output backend with dynamic rate matching on Linux. |
| **WiX Toolset / NSIS** | M7 (Windows) | Optional | Builds Windows `.msi` / `.exe` installers. |
| **create-dmg** | M7 (macOS) | Optional | Builds Universal macOS `.dmg` disk images. |
| **cargo-deb / Flatpak Builder / appimagetool** | M7 (Linux) | Optional | Builds `.deb`, Flatpak, and `.AppImage` packages on Linux. |
| **Squeezelite** | M6 | Optional | Local endpoint for verifying built-in SlimProto PCM/DSD streaming. |
| **GitHub CLI (`gh`)** | Workflow | Optional | Manages repository issues, pull requests, and releases. |

---

## 1. Core Prerequisites (M0+)

### Rust Toolchain (`rustup`)
`rust-toolchain.toml` pins `1.101.0` for this workspace without changing your global default toolchain.

**Install:**
- **Windows:**
  ```powershell
  winget install -e --id Rustlang.Rustup
  rustup toolchain install 1.101.0
  ```
- **macOS / Linux:**
  ```bash
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
  rustup toolchain install 1.101.0
  ```

**Verify:**
```bash
rustc --version
cargo --version
```

**Uninstall:**
- Remove only the pinned workspace toolchain:
  ```bash
  rustup toolchain uninstall 1.101.0
  ```
- Remove `rustup` and all Rust toolchains completely:
  ```bash
  rustup self uninstall
  ```

### C/C++ & Platform UI/Audio Build Tools

#### Windows (Visual Studio Build Tools — *Desktop development with C++*)
**Install:**
```powershell
winget install -e --id Microsoft.VisualStudio.2022.BuildTools --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
```
*(Or open the Visual Studio Installer and check **Desktop development with C++**. Visual Studio 2026 Build Tools works identically if already installed.)*

**Verify:**
```powershell
& "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -property displayName
```

**Uninstall:**
```powershell
winget uninstall -e --id Microsoft.VisualStudio.2022.BuildTools
```
*(Or remove it from the Visual Studio Installer / Windows **Installed apps**.)*

#### macOS (Xcode Command Line Tools)
**Install:**
```bash
xcode-select --install
```

**Verify:**
```bash
xcode-select -p
```

**Uninstall:**
```bash
sudo rm -rf /Library/Developer/CommandLineTools
```

#### Linux (Debian / Ubuntu System Dependencies)
**Install:**
```bash
sudo apt-get update
sudo apt-get install -y \
  build-essential libasound2-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libxcb1-dev libx11-dev libx11-xcb-dev libwayland-dev libfontconfig1-dev \
  libvulkan-dev pkg-config
```

**Verify:**
```bash
pkg-config --modversion alsa xkbcommon vulkan
```

**Uninstall:**
```bash
sudo apt-get remove --purge -y \
  libasound2-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libxcb1-dev libx11-dev libx11-xcb-dev libwayland-dev libfontconfig1-dev \
  libvulkan-dev pkg-config
sudo apt-get autoremove -y
```

---

## 2. Verification & CI Hygiene Tools

### `cargo-deny` (License Policy Check)
Used by the GitHub Actions CI `hygiene` job to audit third-party dependency licenses against `deny.toml`.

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

### FFmpeg (CLI)
Used in M3 to cross-check `ebur128` LUFS/True Peak output within `±0.1 dB` and generate audio test fixtures.

**Install:**
- **Windows:**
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
- **Windows:**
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

## 3. Optional Feature-Gated & C-FFI Build Dependencies

> M3 audio analysis (`ebur128` + `rustfft` 23D acoustic vectors) is **100% pure Rust** and requires neither LLVM/Clang nor CMake. Install the tools below only for optional C-FFI features or matching the Linux CI environment.

### LLVM / Clang (`libclang`)
Needed by `bindgen` for optional C-FFI `-sys` crates (e.g., `--features pipewire` or `--features ffmpeg`).

**Install:**
- **Windows:**
  ```powershell
  winget install -e --id LLVM.LLVM
  # Set LIBCLANG_PATH only if bindgen cannot auto-locate libclang.dll:
  [Environment]::SetEnvironmentVariable("LIBCLANG_PATH", "C:\Program Files\LLVM\bin", "User")
  ```
- **macOS:**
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
- **Windows:**
  ```powershell
  winget uninstall -e --id LLVM.LLVM
  [Environment]::SetEnvironmentVariable("LIBCLANG_PATH", $null, "User")
  ```
- **macOS:**
  ```bash
  brew uninstall llvm
  ```
- **Linux (Debian / Ubuntu):**
  ```bash
  sudo apt-get remove --purge -y clang libclang-dev && sudo apt-get autoremove -y
  ```

### CMake
Needed only when an optional `-sys` crate builds native C libraries from source or when matching Linux CI packages.

**Install:**
- **Windows:**
  ```powershell
  winget install -e --id Kitware.CMake
  ```
- **macOS:**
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
- **Windows:**
  ```powershell
  winget uninstall -e --id Kitware.CMake
  ```
- **macOS:**
  ```bash
  brew uninstall cmake
  ```
- **Linux (Debian / Ubuntu):**
  ```bash
  sudo apt-get remove --purge -y cmake && sudo apt-get autoremove -y
  ```

### FFmpeg Dev Libraries (`--features ffmpeg` / `ffmpeg-next`)
Only required if building the optional `ffmpeg` fallback decoder (`WavPack`, `APE`, `SACD ISO`, WMA, AC3/DTS, HLS).

**Install:**
- **Windows (`vcpkg`):**
  ```powershell
  git clone https://github.com/microsoft/vcpkg.git C:\vcpkg
  C:\vcpkg\bootstrap-vcpkg.bat
  C:\vcpkg\vcpkg.exe install ffmpeg:x64-windows
  [Environment]::SetEnvironmentVariable("FFMPEG_DIR", "C:\vcpkg\installed\x64-windows", "User")
  ```
- **macOS:**
  ```bash
  brew install ffmpeg pkg-config
  ```
- **Linux (Debian / Ubuntu):**
  ```bash
  sudo apt-get install -y \
    libavcodec-dev libavformat-dev libavutil-dev \
    libavfilter-dev libavdevice-dev libswresample-dev pkg-config
  ```

**Uninstall:**
- **Windows (`vcpkg`):**
  ```powershell
  C:\vcpkg\vcpkg.exe remove ffmpeg:x64-windows
  [Environment]::SetEnvironmentVariable("FFMPEG_DIR", $null, "User")
  # Optional: remove vcpkg completely
  Remove-Item -Recurse -Force C:\vcpkg
  ```
- **macOS:**
  ```bash
  brew uninstall ffmpeg pkg-config
  ```
- **Linux (Debian / Ubuntu):**
  ```bash
  sudo apt-get remove --purge -y \
    libavcodec-dev libavformat-dev libavutil-dev \
    libavfilter-dev libavdevice-dev libswresample-dev pkg-config
  sudo apt-get autoremove -y
  ```

### Windows ASIO Driver (Runtime / Testing, No SDK Required)
Retrono uses the pure-Rust, MIT-licensed **`azo`** crate to communicate directly with Windows ASIO drivers over COM. **No Steinberg ASIO SDK download, `CPAL_ASIO_DIR`, or `--features asio` build flag is required.**

At runtime on Windows, install your DAC manufacturer's ASIO driver. For local testing without dedicated ASIO hardware, you can optionally install a virtual ASIO driver such as **FlexASIO**:

**Install (optional virtual driver for testing):**
- Download the latest installer from the `dechamps/FlexASIO` GitHub releases page (or run `winget search FlexASIO` if available in your catalog).

**Uninstall:**
- Remove via Windows **Settings → Apps → Installed apps** (or `winget uninstall FlexASIO`).

### PipeWire Dev Headers (`--features pipewire`, Linux only)
Only required if building the optional `pipewire-rs` output backend on Linux.

**Install:**
```bash
sudo apt-get install -y libpipewire-0.3-dev clang pkg-config
```

**Uninstall:**
```bash
sudo apt-get remove --purge -y libpipewire-0.3-dev && sudo apt-get autoremove -y
```

---

## 4. Packaging & Release Tools (M7)

### Windows (`.msi` / `.exe`)
**Install:**
```powershell
winget install -e --id WiXToolset.WiXToolset
cargo install cargo-wix
# Optional alternative for .exe installers:
winget install -e --id NSIS.NSIS
```

**Uninstall:**
```powershell
cargo uninstall cargo-wix
winget uninstall -e --id WiXToolset.WiXToolset
winget uninstall -e --id NSIS.NSIS
```

### macOS (Universal `.dmg`)
**Install:**
```bash
brew install create-dmg
```

**Uninstall:**
```bash
brew uninstall create-dmg
```

### Linux (`.deb` / `.AppImage` / Flatpak)
**Install:**
```bash
cargo install cargo-deb
sudo apt-get install -y flatpak flatpak-builder
# appimagetool (download from AppImage/appimagetool releases):
sudo install -m 0755 appimagetool-x86_64.AppImage /usr/local/bin/appimagetool
```

**Uninstall:**
```bash
cargo uninstall cargo-deb
sudo apt-get remove --purge -y flatpak-builder && sudo apt-get autoremove -y
sudo rm -f /usr/local/bin/appimagetool
```

---

## 5. Optional Testing & Workflow Utilities

### Squeezelite (M6 SlimProto Verification)
Used to test built-in SlimProto PCM/DSD playback locally without external streamer hardware.

**Install:**
- **Windows:** Download the latest Windows release zip from the `ralph-irving/squeezelite` GitHub releases page and extract to a folder (e.g., `C:\tools\squeezelite`).
- **macOS:**
  ```bash
  brew install squeezelite
  ```
- **Linux (Debian / Ubuntu):**
  ```bash
  sudo apt-get install -y squeezelite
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

### GitHub CLI (`gh`)
**Install:**
- **Windows:** `winget install -e --id GitHub.cli`
- **macOS:** `brew install gh`
- **Linux (Debian / Ubuntu):** `sudo apt-get install -y gh`

**Uninstall:**
- **Windows:** `winget uninstall -e --id GitHub.cli`
- **macOS:** `brew uninstall gh`
- **Linux (Debian / Ubuntu):** `sudo apt-get remove --purge -y gh && sudo apt-get autoremove -y`

---

## 6. Windows `PATH` & Environment Notes

- **Restart your terminal** (or IDE) after installing tools with `winget` or modifying user environment variables so the updated `PATH` and variables take effect.
- **Cygwin / MSYS2 precedence:** If Cygwin or MSYS2 is earlier in your Windows `PATH`, its `link.exe` or `pkg-config` can shadow native MSVC tools when compiling C `-sys` crates. Cargo normally locates MSVC's `link.exe` automatically via Visual Studio Build Tools, but if a native build script fails with linker or `pkg-config` errors, temporarily run the build from a **Developer PowerShell for VS** or place MSVC/vcpkg directories ahead of Cygwin/MSYS2 in `PATH`.
