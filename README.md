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

PRP Launcher supports offline profiles and ely.by accounts. Microsoft account sign-in is not available. ely.by accounts do not authenticate on official Mojang online-mode servers.

Some CurseForge files require a user-provided API key or a manual browser download. Modrinth update checks can tell you when a newer pack version is available, but updates are not installed automatically.

## Build from source

On Windows with the stable Rust toolchain for the x64 MSVC target, run:

```powershell
cargo build --release
```

The executable is created at `target\release\prplauncher.exe`.

## License

The source code is distributed under the [GNU GPL-3.0](LICENSE). PRP Launcher is not affiliated with Mojang, Microsoft, TLauncher, or ely.by.
