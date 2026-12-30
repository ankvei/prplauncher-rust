#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod ely;
mod lang;
mod launcher;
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
    match versions::install_import(
        &settings.minecraft_dir,
        std::path::Path::new(path),
        name,
        true,
        4096,
        false,
        true,
        true,
        game,
        loader,
        None,
        settings.curseforge_api_key.as_deref(),
        versions::InstallCancellation::new(),
        |progress| {
            println!(
                "{} ({}/{}): {}",
                progress.stage, progress.completed, progress.total, progress.detail
            )
        },
    ) {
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
    let settings = launcher::load_settings();
    lang::set_language(&settings.launcher_language);
    match args.as_slice() {
        [flag, ..] if flag == "--import-pack" || flag == "--import-mrpack" => {
            import_cli(&args, &settings)
        }
        [] => match ui::run(settings) {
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
