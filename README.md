# Tether — Native-Window Android App Runner for Windows

Tether runs Android apps inside a self-contained, headless Android-x86_64 VM (QEMU + Windows Hypervisor Platform) and renders each app in its own standalone, resizable native Windows 10/11 window—with no Android home screen, tablet frame, or single-window player.

---

## Features

- **Per-App Native Windows**: Every Android app opens in its own Win32 + Direct3D 11 window (`tether-compositor`) with taskbar icons, Alt-Tab support, DPI-aware resizing, and Desktop/Start Menu shortcuts.
- **Window Toolbar & Android Navigation**:
  - Top toolbar (`32px`): **Rotate** (portrait/landscape), **Screenshot** (saves `.bmp` to `%USERPROFILE%\Pictures\Tether\`), and **Keymapper** toggle (`F8`).
  - Bottom navigation bar (`36px`): **Back**, **Home**, and **Recents**.
- **APK & XAPK Sideloading**: Drag-and-drop `.apk` or split `.xapk` bundles into the Tether Launcher (or onto any running Tether app window), plus `.apk` Windows file association (`tetherd.exe register-apk`).
- **Two-Way Clipboard & File Transfer**: Focus-triggered Windows-to-Android clipboard sync and drag-and-drop file transfer into `/sdcard/Download/`.
- **Audio & Input**: Bidirectional QEMU DirectSound (`dsound` / `ich9-intel-hda`), native mouse, scroll, keyboard (including shifted symbols), XInput gamepad passthrough, and customizable WASD/mouse-to-touch keymapper.
- **Configurable FPS Limiter**: Cap frame streaming at `15`, `30`, `45`, `60`, `90`, `120` FPS, or `Unlimited` from **VM & Settings**.
- **Developer Suite**: Built-in `adb` bridge (`127.0.0.1:15555`), **APK Inspector** (package name, version, SDKs, permissions, ABIs via `aapt2`), and **Live Logcat** viewer.

---

## Architecture

| Layer | Component | Path |
| --- | --- | --- |
| **VM Orchestrator & IPC** | `tetherd` (Rust) | [`crates/tetherd`](crates/tetherd) |
| **Multi-Window Compositor** | `tether-compositor` (Win32 + D3D11 + XInput) | [`crates/tether-compositor`](crates/tether-compositor) |
| **ADB & APK Bridge** | `tether-adb` (Rust) | [`crates/tether-adb`](crates/tether-adb) |
| **Shared Types** | `tether-common` (Rust) | [`crates/tether-common`](crates/tether-common) |
| **Guest Display & Input Agent** | `tether-guest-agent` (Android Java/DEX) | [`guest-agent`](guest-agent) |
| **Desktop Launcher** | Tether Launcher (Tauri v2 + React + TypeScript) | [`launcher`](launcher) |

---

## Prerequisites

1. **Windows 10 / 11 (64-bit)** with **Windows Hypervisor Platform** enabled:
   ```powershell
   Enable-WindowsOptionalFeature -Online -FeatureName HypervisorPlatform
   ```
   *(Reboot Windows if prompted.)*
2. **QEMU for Windows** (`C:\Program Files\qemu\qemu-system-x86_64.exe` or `TETHER_QEMU_PATH`).
3. **Android SDK Platform-Tools** (`adb.exe`, and `aapt2.exe` for the APK Inspector) in `%LOCALAPPDATA%\Android\Sdk\platform-tools\` / `build-tools\`.
4. **Android-x86_64 / BlissOS 14 Image** placed in `data/images/` and configured in `data/profiles/default/profile.json`.

---

## How to Install

### Option A: Windows Installer (Recommended)
1. Download or build `Tether Launcher_0.1.0_x64-setup.exe`.
2. Run the installer (or install silently via PowerShell):
   ```powershell
   Start-Process -FilePath ".\Tether Launcher_0.1.0_x64-setup.exe" -ArgumentList "/S" -Wait
   ```
3. *(Optional)* Register `.apk` double-click file association:
   ```powershell
   & "$env:LOCALAPPDATA\Tether Launcher\resources\tetherd.exe" register-apk
   ```
4. Launch **Tether Launcher** from the Start Menu or Desktop shortcut (`%LOCALAPPDATA%\Tether Launcher\tether-launcher.exe`).

### Option B: Build from Source
Requires **Rust** (stable), **Node.js 20+**, **JDK 17**, and **Android SDK Build-Tools** (`d8` + `android.jar`).

```powershell
# 1. Build the Android guest agent JAR/DEX
.\guest-agent\build.ps1

# 2. Run Rust tests & build release binaries
cargo test --workspace
cargo build --release --workspace

# 3. Stage bundled resources for the Tauri app
Copy-Item target\release\tetherd.exe launcher\src-tauri\resources\tetherd.exe -Force
Copy-Item guest-agent\build\tether-guest-agent.jar launcher\src-tauri\resources\tether-guest-agent.jar -Force

# 4. Build the Tauri Windows NSIS installer
cd launcher
npm install
npm run tauri build -- --bundles nsis
```
The installer is output to `launcher\src-tauri\target\release\bundle\nsis\Tether Launcher_0.1.0_x64-setup.exe`.

---

## How to Use Tether

1. **Start the Android VM**:
   - Open **Tether Launcher** → go to **VM & Settings** → click **Start VM** (or `tetherd.exe boot`).
   - Wait for the sidebar status indicators to show **Android VM: Ready** and **ADB Bridge: Connected**.
2. **Sideload APKs / XAPKs**:
   - Drag and drop any `.apk` or `.xapk` file onto the **App Library** dropzone (or click it to browse).
   - You can also drop an `.apk` onto an open Tether app window to install it, or drop any other file to send it to `/sdcard/Download/`.
3. **Launch Apps in Native Windows**:
   - Click **Launch Window** on any app card in **App Library**.
   - Use the **Shortcut** button on an app card to create a Windows Desktop / Start Menu shortcut that launches that app directly.
4. **Window Controls & Keymapper**:
   - Use the top toolbar to **Rotate** the window, capture a **Screenshot** (`%USERPROFILE%\Pictures\Tether\`), or toggle the **Keymapper** (`F8`).
   - Configure custom key bindings in the **Keymapper** tab.
5. **Performance, FPS Limiter & GPU Notes**:
   - In **VM & Settings**, adjust **CPU Cores**, **Memory (MB)**, and **FPS Limiter** (`15`–`120` FPS or `Unlimited`), then click **Save Profile**.
   - By default, `data/profiles/default/profile.json` boots BlissOS 14 with `nomodeset HWACCEL=0` (SwiftShader CPU OpenGL ES 3.0) for maximum stability on Windows WHPX/QEMU.
6. **Developer Tools**:
   - **APK Inspector**: Drop an `.apk` to inspect its package name, version, SDK targets, ABIs, and permissions before installing.
   - **Live Logcat**: Stream and filter real-time Android logs directly from the VM.
   - **ADB**: Connect directly from any terminal via `adb connect 127.0.0.1:15555`.
