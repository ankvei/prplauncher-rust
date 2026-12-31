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
use super::*;

pub fn check_installation(settings: &LauncherSettings) -> Result<InstallationInfo, String> {
    build_plan(settings).map(|plan| plan.info)
}

pub fn spawn_game_timed(settings: &LauncherSettings) -> Result<(Child, LaunchTimings), String> {
    let preparation_started = Instant::now();
    let offline_skin_server = prepare_ely_launch(settings)?;
    let plan = build_plan_with_offline_skin(settings, offline_skin_server.as_deref())?;
    if settings.use_launcher_language {
        apply_game_language(&plan.info.game_dir, &settings.launcher_language)?;
    }
    let preparation = preparation_started.elapsed();
    let asset_validation = plan.asset_validation;

    let mut command = Command::new(&plan.info.java);
    command
        .args(&plan.java_args)
        .arg(&plan.info.main_class)
        .args(&plan.game_args)
        .current_dir(&plan.info.game_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let spawn_started = Instant::now();
    let child = command
        .spawn()
        .map_err(|error| tf!("launch.error.spawn_java", error = error))?;
    let spawn = spawn_started.elapsed();
    Ok((
        child,
        LaunchTimings {
            preparation,
            asset_validation,
            spawn,
            used_cached_ely_skin: offline_skin_server.is_some(),
        },
    ))
}

pub fn launch_and_wait(settings: &LauncherSettings) -> Result<u8, String> {
    let mut child = super::spawn_game(settings)?;
    let stdout_reader = child
        .stdout
        .take()
        .map(|stream| spawn_console_reader(stream, false));
    let stderr_reader = child
        .stderr
        .take()
        .map(|stream| spawn_console_reader(stream, true));
    let status: ExitStatus = child
        .wait()
        .map_err(|error| tf!("launch.error.wait_game", error = error))?;
    if let Some(reader) = stdout_reader {
        let _ = reader.join();
    }
    if let Some(reader) = stderr_reader {
        let _ = reader.join();
    }
    Ok(status.code().unwrap_or(1) as u8)
}

fn spawn_console_reader<R: Read + Send + 'static>(reader: R, is_error: bool) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            match reader.read_until(b'\n', &mut bytes) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&bytes);
                    if is_error {
                        let _ = std::io::stderr().lock().write_all(line.as_bytes());
                    } else {
                        let _ = std::io::stdout().lock().write_all(line.as_bytes());
                    }
                }
            }
        }
    })
}

pub(super) fn module_path_entries(java_args: &[String]) -> Vec<PathBuf> {
    let mut entries = Vec::new();
    let mut index = 0;
    while index < java_args.len() {
        let argument = &java_args[index];
        let value = if matches!(
            argument.as_str(),
            "-p" | "--module-path" | "--upgrade-module-path"
        ) {
            index += 1;
            java_args.get(index).map(String::as_str)
        } else {
            argument
                .strip_prefix("--module-path=")
                .or_else(|| argument.strip_prefix("--upgrade-module-path="))
                .or_else(|| argument.strip_prefix("-p="))
        };
        if let Some(value) = value {
            entries.extend(std::env::split_paths(std::ffi::OsStr::new(value)));
        }
        index += 1;
    }
    entries
}

fn build_plan(settings: &LauncherSettings) -> Result<LaunchPlan, String> {
    build_plan_with_offline_skin(settings, None)
}

pub(super) fn ensure_natives_argument(java_args: &mut Vec<String>, natives_directory: &str) {
    if java_args
        .iter()
        .any(|argument| argument.starts_with("-Djava.library.path="))
    {
        return;
    }
    java_args.push(format!("-Djava.library.path={natives_directory}"));
}

pub(super) fn ensure_classpath_argument(java_args: &mut Vec<String>, classpath: &str) {
    let classpath_switch = java_args
        .iter()
        .position(|argument| matches!(argument.as_str(), "-cp" | "-classpath" | "--class-path"));
    if let Some(index) = classpath_switch {
        match java_args.get_mut(index + 1) {
            Some(path) if path.is_empty() => *path = classpath.to_owned(),
            Some(_) => {}
            None => java_args.push(classpath.to_owned()),
        }
    } else {
        java_args.push("-cp".to_owned());
        java_args.push(classpath.to_owned());
    }
}

fn build_plan_with_offline_skin(
    settings: &LauncherSettings,
    offline_skin_server: Option<&str>,
) -> Result<LaunchPlan, String> {
    if !cfg!(target_os = "windows") {
        return Err(t("launch.error.only_windows").to_owned());
    }
    let minecraft_dir = &settings.minecraft_dir;
    let version_dir = minecraft_dir
        .join("versions")
        .join(&settings.selected_modpack);
    let profile_files = profile_version_files(minecraft_dir, &settings.selected_modpack)
        .ok_or_else(|| {
            tf!(
                "launch.error.read_version",
                version = settings.selected_modpack,
                error = "no valid modified version JSON and matching client JAR were found in the profile folder"
            )
        })?;
    let version_file = profile_files.metadata_path;
    let mut version: Version =
        serde_json::from_slice(&std::fs::read(&version_file).map_err(|error| {
            tf!(
                "launch.error.read_version",
                version = settings.selected_modpack,
                error = error
            )
        })?)
        .map_err(|error| tf!("launch.error.invalid_version_json", error = error))?;
    if version.id != profile_files.id {
        return Err(t("launch.error.version_id_mismatch").to_owned());
    }
    let main_class = resolved_main_class(&version.main_class, &version.libraries);
    let pack_settings = load_pack_launch_settings(minecraft_dir, &settings.selected_modpack);
    let java_override = if pack_settings.use_launcher_java {
        settings.java_path.clone()
    } else {
        pack_settings.java_path.clone()
    };
    let java = java_override.unwrap_or_else(|| {
        let component = version
            .java_version
            .as_ref()
            .map(|java| java.component.as_str())
            .unwrap_or("java-runtime-epsilon");
        minecraft_dir
            .join("runtime")
            .join(component)
            .join("windows")
            .join(component)
            .join("bin/java.exe")
    });
    if !java.is_file() {
        let required = version
            .java_version
            .as_ref()
            .map(|java| match java.major_version {
                Some(major) => tf!(
                    "launch.required.java",
                    major = major,
                    component = java.component
                ),
                None => tf!("launch.required.runtime", component = java.component),
            })
            .unwrap_or_default();
        return Err(tf!(
            "launch.error.java_missing",
            required = required,
            path = java.display()
        ));
    }
    if settings.width == 0 || settings.height == 0 {
        return Err(t("launch.error.zero_resolution").to_owned());
    }
    if settings.memory_mb < 512 {
        return Err(t("launch.error.memory_too_low").to_owned());
    }

    let has_neoforge_runtime = version
        .libraries
        .iter()
        .any(|library| library.name.starts_with("net.neoforged:neoforge:"))
        || tlauncher_has_neoforge_client_artifacts(&version_dir);
    let classpath =
        build_profile_classpath(minecraft_dir, &version_dir, &version, has_neoforge_runtime)?;
    version.id = settings.selected_modpack.clone();
    let mut classpath = classpath
        .iter()
        .map(|path| path_without_windows_extended_prefix(path))
        .collect::<Vec<_>>();
    let natives_dir = version_dir.join("natives");
    if !natives_dir.is_dir() {
        return Err(tf!(
            "launch.error.natives_missing",
            path = natives_dir.display()
        ));
    }
    let missing_native_files =
        crate::versions::missing_profile_native_files(minecraft_dir, &settings.selected_modpack)?;
    if missing_native_files > 0 {
        return Err(tf!(
            "launch.error.natives_incomplete",
            path = natives_dir.display(),
            count = missing_native_files
        ));
    }
    let asset_index_id = version
        .assets
        .as_deref()
        .unwrap_or(&version.asset_index.id)
        .to_owned();
    let asset_index_path = minecraft_dir
        .join("assets")
        .join("indexes")
        .join(format!("{asset_index_id}.json"));
    let asset_index: AssetIndexFile = serde_json::from_slice(
        &std::fs::read(&asset_index_path)
            .map_err(|error| tf!("launch.error.read_asset_index", error = error))?,
    )
    .map_err(|error| tf!("launch.error.invalid_asset_index", error = error))?;
    let asset_validation_started = Instant::now();
    let missing_assets = count_missing_assets(minecraft_dir, &asset_index);
    let asset_validation = asset_validation_started.elapsed();
    if missing_assets > 0 {
        return Err(tf!("launch.error.missing_assets", count = missing_assets));
    }
    let auth = load_auth(settings, offline_skin_server)?;
    let profile_game_dir = profile_game_directory(minecraft_dir, &settings.selected_modpack);
    let game_dir = path_without_windows_extended_prefix(
        &profile_game_dir
            .canonicalize()
            .map_err(|error| tf!("launch.error.open_game_folder", error = error))?,
    );
    let assets_dir = path_without_windows_extended_prefix(
        &minecraft_dir
            .join("assets")
            .canonicalize()
            .map_err(|error| tf!("launch.error.open_assets_folder", error = error))?,
    );
    let natives_dir = path_without_windows_extended_prefix(
        &natives_dir
            .canonicalize()
            .map_err(|error| tf!("launch.error.open_natives_folder", error = error))?,
    );
    let library_dir = path_without_windows_extended_prefix(&minecraft_dir.join("libraries"));
    let resolution_width = settings.width.to_string();
    let resolution_height = settings.height.to_string();
    let memory = if pack_settings.use_launcher_memory {
        settings.memory_mb
    } else {
        pack_settings.memory_mb
    }
    .clamp(512, max_memory_mb());
    let memory = format!("-Xmx{}M", memory);

    let mut substitutions = HashMap::new();
    substitutions.insert("${auth_player_name}", auth.player_name.as_str());
    substitutions.insert("${auth_uuid}", auth.player_uuid.as_str());
    substitutions.insert("${auth_access_token}", auth.access_token.as_str());
    substitutions.insert("${clientid}", "null");
    substitutions.insert("${auth_xuid}", "null");
    substitutions.insert("${user_properties}", "{}");
    substitutions.insert("${profile_properties}", "{}");
    substitutions.insert("${version_name}", version.id.as_str());
    substitutions.insert(
        "${version_type}",
        version.version_type.as_deref().unwrap_or("release"),
    );
    substitutions.insert("${game_directory}", path_to_str(&game_dir)?);
    substitutions.insert("${assets_root}", path_to_str(&assets_dir)?);
    substitutions.insert("${assets_index_name}", asset_index_id.as_str());
    substitutions.insert("${resolution_width}", resolution_width.as_str());
    substitutions.insert("${resolution_height}", resolution_height.as_str());
    substitutions.insert("${natives_directory}", path_to_str(&natives_dir)?);
    substitutions.insert("${classpath_separator}", ";");
    substitutions.insert("${library_directory}", path_to_str(&library_dir)?);
    substitutions.insert("${launcher_name}", "prplauncher");
    substitutions.insert("${launcher_version}", env!("CARGO_PKG_VERSION"));
    substitutions.insert("${quickPlayPath}", "");
    substitutions.insert("${quickPlaySingleplayer}", "");
    substitutions.insert("${quickPlayMultiplayer}", "");
    substitutions.insert("${quickPlayRealms}", "");

    let features = HashMap::from([
        ("is_demo_user".to_string(), false),
        ("has_custom_resolution".to_string(), true),
        ("has_quick_plays_support".to_string(), false),
        ("is_quick_play_singleplayer".to_string(), false),
        ("is_quick_play_multiplayer".to_string(), false),
        ("is_quick_play_realms".to_string(), false),
    ]);
    let mut java_args = select_arguments(&version.arguments.jvm, &features)?;
    java_args.retain(|argument| !argument.starts_with("-Xmx"));
    java_args.push(memory);
    replace_all(&mut java_args, &substitutions);

    let module_path = module_path_entries(&java_args);
    classpath = filter_classpath_by_module_path(classpath, &module_path);
    if main_class == "cpw.mods.bootstraplauncher.BootstrapLauncher" {
        let conflicts = super::minecraft_package_conflicts(&classpath);
        if !conflicts.is_empty() {
            const MAX_SHOWN_CONFLICTS: usize = 8;
            let mut shown = conflicts
                .iter()
                .take(MAX_SHOWN_CONFLICTS)
                .cloned()
                .collect::<Vec<_>>();
            let remaining = conflicts.len().saturating_sub(shown.len());
            if remaining > 0 {
                shown.push(tf!("launch.error.jpms_more_conflicts", count = remaining));
            }
            return Err(tf!(
                "launch.error.jpms_minecraft_package_conflict",
                providers = shown.join("; ")
            ));
        }
    }
    let classpath_string = std::env::join_paths(&classpath)
        .map_err(|error| tf!("launch.error.build_classpath", error = error))?
        .to_string_lossy()
        .into_owned();
    substitutions.insert("${classpath}", classpath_string.as_str());
    substitutions.insert("${legacyClassPath}", classpath_string.as_str());
    replace_all(&mut java_args, &substitutions);
    ensure_classpath_argument(&mut java_args, &classpath_string);
    ensure_natives_argument(&mut java_args, natives_dir.to_string_lossy().as_ref());
    if let Some((agent, server)) = &auth.java_agent {
        let agent = path_without_windows_extended_prefix(agent);
        let agent = path_to_str(&agent)?;
        java_args.push(format!("-javaagent:{agent}={server}"));
    }
    let mut game_args = select_arguments(&version.arguments.game, &features)?;
    replace_all(&mut game_args, &substitutions);
    if let Some(legacy_arguments) = version.minecraft_arguments.as_deref() {
        let mut legacy_args = split_arguments(legacy_arguments);
        replace_all(&mut legacy_args, &substitutions);
        let additions = legacy_argument_additions(&game_args, &legacy_args);
        game_args.extend(additions);
    }
    ensure_optifine_tweaker(main_class, &version.libraries, &mut game_args);
    if settings.fullscreen && !game_args.iter().any(|arg| arg == "--fullscreen") {
        game_args.push("--fullscreen".to_owned());
    }
    let extra_arguments = if pack_settings.use_launcher_arguments {
        &settings.minecraft_arguments
    } else {
        &pack_settings.minecraft_arguments
    };
    game_args.extend(split_arguments(extra_arguments));

    Ok(LaunchPlan {
        info: InstallationInfo {
            version_id: version.id,
            main_class: main_class.to_owned(),
            java,
            natives: natives_dir,
            game_dir,
            classpath_entries: classpath.len(),
            asset_index_id,
            asset_count: asset_index.objects.len(),
            auth_source: auth.source,
        },
        java_args,
        game_args,
        asset_validation,
    })
}
