# PRP Launcher

<img width="1599" height="852" alt="image" src="https://github.com/user-attachments/assets/7543f5fc-899e-4ee5-818e-a648cb49184a" />


PRP Launcher is a lightweight desktop launcher for Minecraft on Windows, written in Rust with `eframe`/`egui`. It works with a local TLauncher-style `.minecraft` folder (default: `%APPDATA%\.minecraft`): it discovers and manages local modpacks, creates Vanilla, TLauncher-loader, and standalone Vanilla + OptiFine profiles, launches with an offline nickname, ely.by account, or external session, and restores missing game files.

⚠️ Microsoft Authentication Notice:
Official Microsoft account login is currently not implemented. Integrating with official Minecraft services requires registering an application and obtaining manual approval (allowlisting) from Mojang, which is difficult to secure at the current stage of a small independent project.
I intentionally avoid using third-party Client IDs or unofficial workarounds, as doing so violates Microsoft/Mojang terms of service and compromises user account security. Currently, the launcher supports Ely.by and offline profiles.

> **Note on Windows SmartScreen:** `prplauncher.exe` is currently not signed with a commercial code signing certificate. When launching it for the first time, Windows Defender SmartScreen may show a *"Windows protected your PC"* (*"Unknown publisher"*) warning. You can verify the binary's authenticity by checking its SHA-256 hash on the [Releases](https://github.com/ankvei/prplauncher-rust/releases) page — all official binaries are built transparently from this source code via GitHub Actions. To bypass the warning, click **More info** → **Run anyway**.


## Features

- **Modpack management** — scans `<game folder>\versions` for modified game profiles by locating a valid version JSON and its matching client JAR, even when a manually duplicated folder has a different name from the JSON/JAR files and no `TLauncherAdditional.json`. It lets you pick the active modpack, refreshes the list, and opens the modpack folder in Explorer. Each modpack's gear menu can rename it, create an independent copy, set per-pack memory, enable TLauncher skins/capes, or move the pack to the Windows Recycle Bin (with confirmation and path validation). TL skins use the matching in-game nickname; PRP does not currently sign in to a TLauncher account.
- **Modrinth modpacks** — the **Modrinth** button in the header opens a separate window for searching published modpacks through the official Modrinth API. Results can be filtered by Minecraft version, loader (Fabric, Forge, NeoForge, Quilt), category, and sort order; the details pane shows the project description, statistics, and compatible versions. Installing a version downloads its `.mrpack` file over HTTPS from Modrinth's CDN with size and SHA-1/SHA-512 verification, then opens the **Create modpack** window with the modpack name and install settings prefilled. The downloaded archive is installed with the same `.mrpack` importer used for local files.
- **Create modpack** — builds a self-contained version folder from vanilla, a TLauncher loader, or OptiFine installed directly over Vanilla (without Forge/Fabric). For OptiFine, PRP reads the official OptiFine build list, downloads and validates the installer, provisions the Minecraft-matched Java runtime, and installs into an isolated temporary Vanilla profile for modern Minecraft versions; older OptiFine releases use the same standalone metadata/library layout used by launchers such as TLauncher. The generated version metadata and libraries are imported into a new TLauncher-compatible profile. Choose the loader, Minecraft version, loader/build version, name, memory (shared launcher memory or a per-pack override), and whether to enable TLauncher skins/capes. Forge/Fabric packs get the compatible TL SkinCape mod; vanilla and standalone OptiFine use TLauncher's `activateSkinCapeForUserVersion` flag plus its tweaker library. The launcher downloads the client JAR, Windows libraries, natives, and assets over HTTPS with SHA-1 and size verification, writes TLauncher-compatible metadata, and creates the standard folders (`mods`, `config`, `resourcepacks`, `shaderpacks`, `saves`, `logs`, `screenshots`). Installation runs in a temporary staging folder and is moved into place only after validation; existing profiles are not modified.
- **Launch and repair** — resolves Java from `<game folder>\runtime` (or a custom `java.exe`), validates the classpath, natives, and assets before launch, and passes resolution, fullscreen, language, and extra arguments. If **Use launcher language in game** is enabled, the launcher writes the `lang:<code>` line into the modpack's `options.txt` (`versions\<name>\options.txt`) right before launch, preserving all other lines and line endings; when disabled, `options.txt` is never touched. If files are missing, it offers to repair the profile by downloading only the missing Java runtime files, libraries, assets, client JAR, and natives, without overwriting mods, saves, profile JSON, or settings. The repair dialog shows the missing file count and estimated download size and checks free disk space first.
- **Accounts** — offline nickname (1–16 characters: Latin letters, digits, `_`) stored in `.minecraft\.prplauncher\profile.json`; changing the nickname preserves the existing UUID, and a valid nickname is saved when the field loses focus, on Enter, before launch, and when the launcher is closed without launching. If no local profile exists yet, an offline account from `TLauncherProfiles.json` is used as a fallback. For an external session, set all three environment variables `MC_PLAYER_NAME`, `MC_PLAYER_UUID`, and `MC_ACCESS_TOKEN` (these override ely.by and the offline profile).
- **ely.by accounts** — the green **E** button next to the nickname field opens the ely.by account manager in its own window. Sign in with an ely.by login (or email) and password; if the account is protected with two-factor authentication, the launcher asks for the 2FA code and sends it together with the password. The password is never stored. You can keep several accounts, switch the active one, refresh the session and skin, open <https://ely.by/skins> to change the skin in the browser, remove an account (with confirmation and best-effort session invalidation), or choose **Play without ely.by**. The active account locks the nickname field and is normally launched through the verified `authlib-injector` v1.2.8 Java agent. If session refresh fails and both a verified injector and a previously cached skin are available, PRP can provide that cached profile and texture through a loopback-only local service for singleplayer. This does not refresh an expired account session or provide online/multiplayer authentication. Skins are downloaded from `skinsystem.ely.by` on a background thread, cached locally, and shown as a 2D front preview (with a built-in fallback skin). ely.by accounts do not work on official Mojang online-mode servers.
- **Detachable windows** — **Settings**, **Create modpack**, the **Modrinth** browser, and the **ely.by account manager** open as separate native windows that can be moved, resized, and placed outside the main launcher window. Modpack settings open inside the launcher window from the pack's gear button. Clicking a header button (or the green **E** button) again focuses the existing window instead of opening a duplicate; when the launcher is hidden during the game, detachable windows are hidden too and restored afterwards. Confirmation dialogs (profile repair and modpack removal) stay inside the main launcher window.
- **Settings** — game folder, launcher language (Russian/English), use the launcher language in-game (via `options.txt`), hide the launcher while the game is running, resolution and fullscreen, extra launch arguments, custom Java executable, and default memory allocation (512–16247 MB). Per-modpack memory and TLauncher skin/cape settings live in the modpack gear menu.
- **Built-in console** — selectable log text, **Copy all** and **Clear** buttons, launch preparation timings, Java spawn time, and Minecraft loading milestones.

## Requirements

- Windows 10/11 (x64). Windows-only features include the Windows GUI subsystem, the `.minecraft\runtime` Java layout, and moving folders to the Recycle Bin.
- To build and run from source:
  - Rust via rustup with the `stable-x86_64-pc-windows-gnu` toolchain;
  - MSYS2 MinGW-w64 with `gcc.exe` and `windres.exe` in `C:\msys64\mingw64\bin`;
  - Cargo at `%USERPROFILE%\.cargo\bin\cargo.exe`.
- Internet access is needed to fetch version catalogs and download Minecraft/loader/OptiFine files. ely.by login and normal session refresh also require network access; cached-skin fallback is available only when the verified injector and a previously cached skin are already present.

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

The binary is named `prplauncher.exe`. Release builds use the Windows GUI subsystem (`windows_subsystem = "windows"`), so no console window opens, and the icon from `prplauncher.rc` is embedded via `windres`. The OptiFine Java installer is also started without a console window. Debug builds keep the console subsystem.

## Command-line options

Pass these through `.\run.ps1 <option>` or run the built `prplauncher.exe` directly:

- `--check` — validates the currently selected local profile and prints version, Java path, classpath entry count, asset index status, authentication source, local modpacks, and natives path.
- `--check-version <id>` — same check for a specific profile without changing the selected modpack.
- `--repair-check <id>` — builds a repair plan for a profile and reports the version, missing file count, and known download-size subtotal without downloading game files. If a missing file has no size metadata, the launcher reports a conservative disk-space reservation instead of presenting the subtotal as exact.
- `--launch` — launches the selected profile directly and waits for Minecraft to exit (returns its exit code).
- `--launch-version <id>` — launches a specific profile directly.
- `--catalog-check` — queries the TLauncher catalog and prints available loaders, Minecraft version counts, and the latest compatible loader build for the first version of each loader.
- `--installer-check` — validates the latest available loader metadata (Fabric if present, otherwise the first loader) without downloading game files.

## Files and locations

- **Launcher settings:** `%APPDATA%\prplauncher\settings.json` (includes the selected `active_ely_account`, if any).
- **ely.by accounts:** `%APPDATA%\prplauncher\ely_accounts.json` — stored profiles (account id/UUID, username, login, client token, access token). On Windows, session tokens are protected with DPAPI for the current Windows user; legacy plaintext token fields are read and protected the next time the account file is saved. Passwords and 2FA codes are never saved.
- **authlib-injector:** `%APPDATA%\prplauncher\authlib-injector\1.2.8\authlib-injector.jar`, downloaded on demand before launching with an ely.by account and verified against a pinned SHA-256 hash (with a mirror and a GitHub release fallback).
- **Skin cache:** `%APPDATA%\prplauncher\skins\<sha1(account id)>.png`.
- **Game folder:** `%APPDATA%\.minecraft` by default; can be changed in Settings.
- **Launcher workspace:** `<game folder>\.prplauncher\` containing `launcher.json` (workspace schema marker) and `profile.json` (offline nickname and UUID).
- **Modpacks:** `<game folder>\versions\<name>\` with `<name>.json`, `<name>.jar`, `natives\`, and `TLauncherAdditional.json` (modpack metadata and per-pack memory settings).
- **Shared game data:** `<game folder>\libraries`, `<game folder>\assets`, and `<game folder>\runtime` (Java runtime).

Selecting another modpack in the main window loads its memory override from `TLauncherAdditional.json` and saves the selection to the settings file.

## Localization

Translations live in `src/lang/*.json` (`ru.json` and `en.json` currently) and are embedded into the binary at build time by `build.rs`, which scans the folder and generates the language table. The initial language is detected from the Windows display language, defaulting to English. Each file contains `meta.name`, `meta.minecraft` (the Minecraft language code written into `options.txt` as `lang:<code>` when the setting is enabled), and a `strings` map. All language files must have the same keys; this is enforced by a unit test. To add a language, copy an existing JSON file, translate the values, and rebuild.

## Project layout

- `src/main.rs` — entry point and command-line handling.
- `src/ui.rs` — application state and main-window behavior; `src/ui/components.rs` contains shared controls, `src/ui/modrinth.rs` contains the Modrinth browser window, and `src/ui/windows.rs` contains detachable-window views.
- `src/launcher.rs` — launcher types and modpack-management entry points; `src/launcher/accounts.rs` handles settings and local profiles, and `src/launcher/launch.rs` handles game planning and launch.
- `src/ely.rs` — ely.by authentication, account storage, session refresh/invalidation, authlib-injector download/verification, skin cache/preview, and the loopback cached-skin service.
- `src/versions.rs` — shared version/install types and download support; `src/versions/catalog.rs` handles catalogs, `src/versions/install.rs` handles profile creation, `src/versions/import.rs` inspects and imports archives, `src/versions/modrinth.rs` imports `.mrpack` modpacks, `src/versions/modrinth_api.rs` implements the Modrinth search/version API and verified `.mrpack` download, and `src/versions/repair.rs` handles dependency planning and repair.
- `src/lang/mod.rs`, `src/lang/*.json` — localization runtime and translation files.
- `build.rs`, `prplauncher.rc` — build script (language table and Windows icon embedding).
- `run.ps1` — development build-and-run helper for PowerShell.

## Current limitations

- Windows only.
- No Microsoft/Mojang account login: only offline accounts, ely.by accounts, or an externally provided `MC_*` session are supported.
- ely.by accounts do not work on official Mojang online-mode servers. Normal ely.by session refresh requires internet; the cached-skin fallback is for singleplayer and does not guarantee offline multiplayer or an unexpired session.
- TL SkinCape may require internet to fetch player skins; offline display is not guaranteed by PRP.
- **Refresh** rescans locally installed versions; the Modrinth window searches and installs published modpacks only and does not download individual mods or modpack updates.
- Creating a modpack or installing from Modrinth installs the base game, loader, and (for Modrinth modpacks) the files listed in the `.mrpack` manifest; other mods must be added to its `mods` folder manually.
- Automatic file repair requires `TLauncherAdditional.json` with modpack metadata (profiles created by the launcher include it).
- Skins are shown as a 2D front preview and managed on <https://ely.by/skins> in the browser; uploading skins/capes inside the launcher is not implemented.

PRP Launcher is not affiliated with Mojang, Microsoft, TLauncher, or ely.by.

## Code Signing

Free code signing provided by [SignPath.io](https://signpath.io), certificate by [SignPath Foundation](https://signpath.org).

## License & Copyright

The source code is distributed under the GNU GPL-3.0 license. Copyright (C) 2026 ankvei.

The name “PRP Launcher” and its logo belong to the author and may not be used to promote derivative or third-party products without explicit permission.
