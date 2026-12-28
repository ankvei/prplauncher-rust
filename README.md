# pidorclient2.0

Windows desktop launcher for the locally installed TLauncher Minecraft profiles in `%APPDATA%\.minecraft`.

## Run

```powershell
.\run.ps1
```

The release GUI executable is `dist\pidorclient.exe`. It is built with the Windows GUI subsystem, so it does not open a separate console. The in-app console remains visible and receives the game's stdout/stderr.

Diagnostic commands:

```powershell
.\run.ps1 --check
.\run.ps1 --check-version test
.\run.ps1 --catalog-check
.\run.ps1 --installer-check
.\run.ps1 --launch
```

`--check` verifies the selected local profile. `--check-version <id>` checks a specific profile without changing the saved selection. `--catalog-check` queries TLauncher loader/version catalogs. `--installer-check` validates the current latest Fabric profile metadata without downloading/installing it. `--launch` starts the selected profile without the GUI.

## Creating a modpack profile

The **Создать** button queries TLauncher MPS for supported Minecraft loader types, game versions and compatible loader builds. It then builds a standalone profile under `.minecraft\versions\<name>` using:

- Official Mojang version manifest/client metadata and TLauncher loader metadata.
- Client JAR, applicable Windows libraries, Windows native archives and game assets.
- SHA-1 and declared-size checks before each downloaded file is accepted.
- A temporary profile folder which is renamed to its final name only after the downloads and metadata are ready.
- TLauncher-compatible `TLauncherAdditional.json` and the normal instance folders (`mods`, `config`, `resourcepacks`, `shaderpacks`, `saves`, etc.).

Downloading a new version includes its full asset index and referenced asset objects; this may use substantial disk space and network traffic. HTTPS is required. TLauncher library URLs on `res.tlauncher.org` are upgraded to its HTTPS CDN endpoint. The installer refuses other insecure HTTP URLs.

A modpack with a Java runtime not present in `.minecraft\runtime` can still be created, but launch validation will ask you to select/install the required Java in settings.

## Per-pack settings and nickname

Global preferences are stored separately in `%APPDATA%\pidorclient\settings.json`. The settings window also edits the selected pack's RAM mode/value in its `TLauncherAdditional.json` while preserving other metadata.

Free-profile nickname edits update TLauncher profile fields on blur and before launch; the existing UUID is retained. Authentication tokens are not read or printed for the free profile.

## Scope

- The **Обновить** button rescans locally installed versions; it does not browse/install a curated public modpack catalogue yet.
- Creating a profile selects its Minecraft version and loader, but does not yet include mods from the MPS modpack catalogue. The new profile can be extended with mods later.
- TL Skin & Cape installation and skin display are intentionally deferred until the profile/download workflow is stable.
