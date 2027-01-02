// Copyright (C) 2026 ankvei
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See the
// GNU General Public License for more details.
//
// You should have received a copy of the GNU General Public License
// along with this program. If not, see <https://www.gnu.org/licenses/>.
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod ely;
pub mod error;
mod lang;
mod launcher;
mod net;
mod storage;
mod ui;
mod versions;

use std::process::ExitCode;

fn import_cli(args: &[String], settings: &launcher::LauncherSettings) -> ExitCode {
    let Some(path) = args.get(1) else {
        eprintln!("missing archive path");
        return ExitCode::FAILURE;
    };
    let mut name = None;
    let mut game = None;
    let mut loader = None;
    let mut index = 2;
    while index < args.len() {
        let Some(value) = args.get(index + 1) else {
            eprintln!("missing value for {}", args[index]);
            return ExitCode::FAILURE;
        };
        match args[index].as_str() {
            "--name" => name = Some(value.as_str()),
            "--mc-version" => game = Some(value.as_str()),
            "--loader" => loader = Some((value.as_str(), "")),
            other => {
                eprintln!("unknown import option: {other}");
                return ExitCode::FAILURE;
            }
        }
        index += 2;
    }
    let result = versions::install_import(
        &settings.minecraft_dir,
        std::path::Path::new(path),
        versions::ImportInstallOptions {
            name_override: name,
            use_launcher_memory: true,
            memory_mb: settings.memory_mb,
            tl_skin_cape: false,
            include_saves: true,
            include_options: true,
            game_override: game,
            loader_override: loader,
            selected_profile_id: None,
            curseforge_api_key: settings.curseforge_api_key.as_deref(),
            manual_download_directory: settings.curseforge_download_directory.clone(),
            manual_download_path: std::sync::Arc::new(std::sync::Mutex::new(None)),
        },
        versions::InstallCancellation::new(),
        |progress| {
            println!(
                "{} ({}/{}): {}",
                progress.stage, progress.completed, progress.total, progress.detail
            )
        },
    );
    let result = result.and_then(|name| {
        launcher::save_pack_launch_settings(
            &settings.minecraft_dir,
            &name,
            &launcher::PackLaunchSettings {
                use_launcher_memory: true,
                use_launcher_java: true,
                use_launcher_arguments: true,
                memory_mb: settings.memory_mb,
                java_path: None,
                minecraft_arguments: String::new(),
                tl_skin_cape: false,
            },
        )?;
        Ok(name)
    });
    match result {
        Ok(name) => {
            println!("Modpack installed: {name}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Modpack import failed: {error}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let loaded_settings = match launcher::load_settings() {
        Ok(loaded) => loaded,
        Err(error) => {
            eprintln!("{}", error.user_message().render());
            return error.exit_code();
        }
    };
    let settings = loaded_settings.settings;
    lang::set_language(&settings.launcher_language);
    if !args.is_empty() {
        for warning in &loaded_settings.warnings {
            eprintln!("{}", warning.render());
        }
    }
    match args.as_slice() {
        [flag, ..] if flag == "--import-pack" || flag == "--import-mrpack" => {
            import_cli(&args, &settings)
        }
        [] => match ui::run(settings, loaded_settings.warnings) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("could not start launcher UI: {error}");
                ExitCode::FAILURE
            }
        },
        [flag] if flag == "--check" => match launcher::check_installation(&settings) {
            Ok(info) => {
                println!("version: {} ({})", info.version_id, info.main_class);
                println!("Java: {}", info.java.display());
                println!("Windows classpath entries: {}", info.classpath_entries);
                println!(
                    "asset index: {} ({} objects, all present)",
                    info.asset_index_id, info.asset_count
                );
                println!("authentication source: {}", info.auth_source);
                let packs = launcher::discover_modpacks(&settings.minecraft_dir);
                println!(
                    "local modpacks: {}",
                    packs
                        .iter()
                        .map(|pack| pack.id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                println!("natives: {}", info.natives.display());
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("launcher check failed: {error}");
                ExitCode::FAILURE
            }
        },
        [flag, version_id] if flag == "--check-version" => {
            let mut check_settings = settings.clone();
            check_settings.selected_modpack = version_id.clone();
            match launcher::check_installation(&check_settings) {
                Ok(info) => {
                    println!("version: {} ({})", info.version_id, info.main_class);
                    println!("Java: {}", info.java.display());
                    println!("Windows classpath entries: {}", info.classpath_entries);
                    println!(
                        "asset index: {} ({} objects, all present)",
                        info.asset_index_id, info.asset_count
                    );
                    println!("natives: {}", info.natives.display());
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("version check failed: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        [flag, version_id] if flag == "--repair-check" => {
            let mut repair_settings = settings.clone();
            repair_settings.selected_modpack = version_id.clone();
            match versions::inspect_profile_repair(
                &repair_settings.minecraft_dir,
                version_id,
                repair_settings.java_path.as_deref(),
            ) {
                Ok(plan) => {
                    println!("version: {}", plan.version_id());
                    println!("missing files: {}", plan.missing_files());
                    if plan.unknown_size_files() == 0 {
                        println!("estimated download: {} bytes", plan.download_bytes());
                    } else {
                        println!(
                            "known download subtotal: {} bytes; conservative reserved space: {} bytes ({} file sizes unknown)",
                            plan.download_bytes(),
                            plan.required_space_bytes(),
                            plan.unknown_size_files()
                        );
                    }
                    if plan.missing_files() == 0 {
                        println!("profile dependencies are present");
                    }
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("repair preflight failed: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        [flag] if flag == "--launch" => match launcher::launch_and_wait(&settings) {
            Ok(code) => ExitCode::from(code),
            Err(error) => {
                eprintln!("game launch failed: {error}");
                ExitCode::FAILURE
            }
        },
        [flag, version_id] if flag == "--launch-version" => {
            let mut launch_settings = settings.clone();
            launch_settings.selected_modpack = version_id.clone();
            match launcher::launch_and_wait(&launch_settings) {
                Ok(code) => ExitCode::from(code),
                Err(error) => {
                    eprintln!("game launch failed: {error}");
                    ExitCode::FAILURE
                }
            }
        }
        [flag] if flag == "--installer-check" => match versions::inspect_latest_profile() {
            Ok(summary) => {
                println!("installer metadata check: {summary}");
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("installer metadata check failed: {error}");
                ExitCode::FAILURE
            }
        },
        [flag] if flag == "--catalog-check" => match versions::load_catalog() {
            Ok(catalog) => {
                for loader in catalog.loader_types {
                    let count = catalog
                        .game_versions
                        .get(&loader.id)
                        .map(Vec::len)
                        .unwrap_or_default();
                    println!("{}: {} Minecraft versions", loader.name, count);
                    if let Some(game) = catalog
                        .game_versions
                        .get(&loader.id)
                        .and_then(|games| games.first())
                    {
                        match versions::load_loader_versions(game, &loader) {
                            Ok(loader_versions) => println!(
                                "  {} {} compatible loader versions; latest {}",
                                game.name,
                                loader_versions.len(),
                                loader_versions
                                    .first()
                                    .map(|version| version.name.as_str())
                                    .unwrap_or("none")
                            ),
                            Err(error) => println!("  {}: {error}", game.name),
                        }
                    }
                }
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("catalog request failed: {error}");
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!("usage: prplauncher [--check | --check-version <id> | --repair-check <id> | --launch | --launch-version <id> | --installer-check | --catalog-check | --import-pack <path> [--name <name>] [--mc-version <ver>] [--loader <type>] | --import-mrpack <path> (alias)]");
            ExitCode::FAILURE
        }
    }
}
