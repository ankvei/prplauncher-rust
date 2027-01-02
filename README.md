# PRP Launcher

<img width="1599" height="852" alt="image" src="https://github.com/user-attachments/assets/7543f5fc-899e-4ee5-818e-a648cb49184a" />

**A lightweight Minecraft launcher for Windows.** Manage local profiles, create or import modpacks, and launch the game from one place.

[**Download for Windows**](https://github.com/ankvei/prplauncher-rust/releases/latest) · [Source code](https://github.com/ankvei/prplauncher-rust) · [License](LICENSE)

## What you can do

- Launch and manage local Minecraft profiles, including TLauncher-compatible modpacks.
- Create Vanilla profiles, profiles with supported mod loaders, and standalone Vanilla + OptiFine profiles.
- Import modpacks from Modrinth (`.mrpack`), CurseForge, MultiMC/Prism, and supported ZIP archives; browse and install Modrinth modpacks in the launcher.
- Restore missing game files without replacing your mods or saved worlds.
- Set memory, Java, game resolution, language, and other launch options.

## Get started

1. Download `prplauncher.exe` from [Releases](https://github.com/ankvei/prplauncher-rust/releases/latest).
2. Run the file — no installer is needed.
3. Select your Minecraft game folder in **Settings** if it is not already set. The default is `%APPDATA%\.minecraft`.
4. Choose a profile and click **Launch**.

**Requirements:** Windows 10 or 11, 64-bit. Internet access is needed to download Minecraft files, mod loaders, and modpacks.

## Accounts and compatibility

PRP Launcher supports offline profiles and ely.by accounts. Microsoft account sign-in is not available. Offline profiles and ely.by accounts cannot pass standard Mojang session checks on servers with `online-mode=true`; ely.by works only when the server is configured for ely.by authentication (authlib-injector). Use a launcher with Microsoft sign-in, such as Prism, for standard online-mode servers.

Some CurseForge files require a user-provided API key or a manual browser download. Modrinth update checks can tell you when a newer pack version is available, but updates are not installed automatically.

## Build from source

Install the stable Rust toolchain and Visual Studio Build Tools 2022 with the **Desktop development with C++** workload. The workload provides the MSVC linker and Windows SDK.

Use the project script for release builds and for incremental MSVC debug builds, checks, tests, or a debug run. It loads the Visual Studio developer environment automatically:

```powershell
.\scripts\dev.ps1 -Task release
.\scripts\dev.ps1 -Task check
.\scripts\dev.ps1 -Task build
.\scripts\dev.ps1 -Task test
.\scripts\dev.ps1 -Task run
```

Debug runs use `RUST_BACKTRACE=full` and write the launcher's in-app console to `%APPDATA%\.minecraft\.prplauncher\logs\launcher-debug-*.log`. To collect those logs together with Minecraft `latest.log`, crash reports, and environment details:

```powershell
.\scripts\collect-debug.ps1
# For a non-default game folder:
.\scripts\collect-debug.ps1 -MinecraftDir "D:\Games\.minecraft"
```

The collector includes recent launcher/debug build logs and Minecraft logs. Review the generated archive before sharing it: logs can contain usernames, local paths, server addresses, or chat. Scripted binaries are created at `target\x86_64-pc-windows-msvc\release\prplauncher.exe` (release) and `target\x86_64-pc-windows-msvc\debug\prplauncher.exe` (debug).

## License

The source code is distributed under the [GNU GPL-3.0](LICENSE). PRP Launcher is not affiliated with Mojang, Microsoft, TLauncher, or ely.by.
