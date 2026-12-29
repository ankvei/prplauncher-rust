# PRP Launcher

PRP Launcher is a lightweight desktop launcher for Minecraft on Windows, written in Rust with `eframe`/`egui`. It works with a local TLauncher-style `.minecraft` folder (default: `%APPDATA%\.minecraft`): it discovers and manages local modpacks, creates new loader profiles from Mojang and TLauncher metadata, launches the game with an offline nickname or an external session, and restores missing game files.

## Features

- **Modpack management** — scans `<game folder>\versions` for installed profiles (`<id>.json` + `<id>.jar`), lets you pick the active modpack, refreshes the list, opens the modpack folder in Explorer, and removes a modpack by moving its entire folder to the Windows Recycle Bin (with confirmation and path validation).
- **Create modpack** — builds a self-contained version folder from vanilla or a loader from the TLauncher catalog. Choose the loader, Minecraft version, loader version, name, and memory (shared launcher memory or a per-pack override). The launcher downloads the client JAR, Windows libraries, natives, and assets over HTTPS with SHA-1 and size verification, writes `TLauncherAdditional.json`, and creates the standard folders (`mods`, `config`, `resourcepacks`, `shaderpacks`, `saves`, `logs`, `screenshots`). Installation runs in a temporary staging folder and is moved into place only after validation; existing profiles are not modified.
- **Launch and repair** — resolves Java from `<game folder>\runtime` (or a custom `java.exe`), validates the classpath, natives, and assets before launch, and passes resolution, fullscreen, language, and extra arguments. If files are missing, it offers to repair the profile by downloading only the missing Java runtime files, libraries, assets, client JAR, and natives, without overwriting mods, saves, profile JSON, or settings. The repair dialog shows the missing file count and estimated download size and checks free disk space first.
- **Accounts** — offline nickname (1–16 characters: Latin letters, digits, `_`) stored in `.minecraft\.prplauncher\profile.json`; changing the nickname preserves the existing UUID. If no local profile exists yet, the free account from `TLauncherProfiles.json` is used as a fallback. For an external session, set all three environment variables `MC_PLAYER_NAME`, `MC_PLAYER_UUID`, and `MC_ACCESS_TOKEN`.
- **Settings** — game folder, launcher language (Russian/English), use the launcher language in-game (`--lang`), hide the launcher while the game is running, resolution and fullscreen, extra launch arguments, custom Java executable, default memory allocation (512–16247 MB), and per-modpack memory override.
- **Built-in console** — selectable log text, **Copy all** and **Clear** buttons, launch preparation timings, Java spawn time, and Minecraft loading milestones.

## Requirements

- Windows 10/11 (x64). Windows-only features include the Windows GUI subsystem, the `.minecraft\runtime` Java layout, and moving folders to the Recycle Bin.
- To build and run from source:
  - Rust via rustup with the `stable-x86_64-pc-windows-gnu` toolchain;
  - MSYS2 MinGW-w64 with `gcc.exe` and `windres.exe` in `C:\msys64\mingw64\bin`;
  - Cargo at `%USERPROFILE%\.cargo\bin\cargo.exe`.
- Internet access is needed to fetch the version catalog and download game files.

## Running

Start the launcher from PowerShell:

```powershell
.\run.ps1
```

`run.ps1` checks the expected toolchain locations, sets `PATH`, uses `%LOCALAPPDATA%\Temp\opencode\prplauncher-target` as `CARGO_TARGET_DIR`, and runs `cargo +stable-x86_64-pc-windows-gnu run`. Any arguments passed to `run.ps1` are forwarded to the launcher.

To build a release executable manually:

```powershell
$env:PATH = "C:\msys64\mingw64\bin;$env:USERPROFILE\.cargo\bin;$env:PATH"
cargo +stable-x86_64-pc-windows-gnu build --release
```

The binary is named `prplauncher.exe`. Release builds use the Windows GUI subsystem (`windows_subsystem = "windows"`), so no console window opens, and the icon from `prplauncher.rc` is embedded via `windres`. Debug builds keep the console subsystem.

## Command-line options

Pass these through `.\run.ps1 <option>` or run the built `prplauncher.exe` directly:

- `--check` — validates the currently selected local profile and prints version, Java path, classpath entry count, asset index status, authentication source, local modpacks, and natives path.
- `--check-version <id>` — same check for a specific profile without changing the selected modpack.
- `--repair-check <id>` — builds a repair plan for a profile and reports the version, missing file count, and estimated download size without downloading anything.
- `--launch` — launches the selected profile directly and waits for Minecraft to exit (returns its exit code).
- `--launch-version <id>` — launches a specific profile directly.
- `--catalog-check` — queries the TLauncher catalog and prints available loaders, Minecraft version counts, and the latest compatible loader build for the first version of each loader.
- `--installer-check` — validates the latest available loader metadata (Fabric if present, otherwise the first loader) without downloading game files.

## Files and locations

- **Launcher settings:** `%APPDATA%\prplauncher\settings.json`.
- **Game folder:** `%APPDATA%\.minecraft` by default; can be changed in Settings.
- **Launcher workspace:** `<game folder>\.prplauncher\` containing `launcher.json` (workspace schema marker) and `profile.json` (offline nickname and UUID).
- **Modpacks:** `<game folder>\versions\<name>\` with `<name>.json`, `<name>.jar`, `natives\`, and `TLauncherAdditional.json` (modpack metadata and per-pack memory settings).
- **Shared game data:** `<game folder>\libraries`, `<game folder>\assets`, and `<game folder>\runtime` (Java runtime).

Selecting another modpack in the main window loads its memory override from `TLauncherAdditional.json` and saves the selection to the settings file.

## Localization

Translations live in `src/lang/*.json` (`ru.json` and `en.json` currently) and are embedded into the binary at build time by `build.rs`, which scans the folder and generates the language table. The initial language is detected from the Windows display language, defaulting to English. Each file contains `meta.name`, `meta.minecraft` (the Minecraft language code passed via `--lang` when enabled), and a `strings` map. All language files must have the same keys; this is enforced by a unit test. To add a language, copy an existing JSON file, translate the values, and rebuild.

## Project layout

- `src/main.rs` — entry point and command-line handling.
- `src/ui.rs` — `egui` interface, dialogs, and application state.
- `src/launcher.rs` — settings, workspace initialization, modpack discovery, authentication, launch arguments, and Recycle Bin removal.
- `src/versions.rs` — catalog loading, modpack creation, download verification, and repair planning/execution.
- `src/lang/mod.rs`, `src/lang/*.json` — localization runtime and translation files.
- `build.rs`, `prplauncher.rc` — build script (language table and Windows icon embedding).
- `run.ps1` — development build-and-run helper for PowerShell.

## Current limitations

- Windows only.
- No Microsoft/Mojang account login: only offline/free profiles or an externally provided `MC_*` session are supported.
- **Refresh** scans locally installed versions only; there is no public modpack browser or mod downloader.
- Creating a modpack installs the base game and loader only; mods must be added to its `mods` folder manually.
- Automatic file repair requires `TLauncherAdditional.json` with modpack metadata (profiles created by the launcher include it).
- Skin and cape management is not implemented.

PRP Launcher is not affiliated with Mojang, Microsoft, or TLauncher.
