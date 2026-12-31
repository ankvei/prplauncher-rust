use std::env;
use std::path::PathBuf;

fn main() {
    generate_language_table();

    println!("cargo:rerun-if-changed=src/icons/icon.ico");
    println!("cargo:rerun-if-changed=prplauncher.rc");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        #[cfg(windows)]
        compile_windows_resources();
    }
}

/// Adds Windows version information, the application icon, and a modern
/// compatibility manifest to the executable.
#[cfg(windows)]
fn compile_windows_resources() {
    const MANIFEST: &str = r#"
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{e2011457-1546-43c5-a5fe-008deee3d3f0}" />
      <supportedOS Id="{35138b9a-5d96-4fbd-8e2d-a2440225f93a}" />
      <supportedOS Id="{4a2f28e3-53b9-4441-ba9c-d69d4a4a6e38}" />
      <supportedOS Id="{1f676c76-80e1-4239-95bb-83d0f6d0da78}" />
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}" />
    </application>
  </compatibility>
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security>
      <requestedPrivileges>
        <requestedExecutionLevel level="asInvoker" uiAccess="false" />
      </requestedPrivileges>
    </security>
  </trustInfo>
</assembly>
"#;

    let manifest_dir = PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR").expect("Cargo did not set CARGO_MANIFEST_DIR"),
    );
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo did not set OUT_DIR"));
    let description =
        env::var("CARGO_PKG_DESCRIPTION").expect("Cargo package description is missing");
    let version = env::var("CARGO_PKG_VERSION").expect("Cargo package version is missing");
    let version_parts = windows_version_parts(&version);
    let manifest_path = out_dir.join("prplauncher.manifest");
    std::fs::write(&manifest_path, MANIFEST).expect("Could not write Windows manifest");

    let rc_template = std::fs::read_to_string(manifest_dir.join("prplauncher.rc"))
        .expect("Could not read prplauncher.rc");
    let rc = rc_template
        .replace("@FILE_VERSION@", &version_parts)
        .replace("@VERSION@", &version)
        .replace("@DESCRIPTION@", &description)
        .replace(
            "@ICON_PATH@",
            &manifest_dir
                .join("src/icons/icon.ico")
                .display()
                .to_string()
                .replace('\\', "/"),
        )
        .replace(
            "@MANIFEST_PATH@",
            &manifest_path.display().to_string().replace('\\', "/"),
        );
    assert!(
        !rc.contains('@'),
        "Windows resource template contains an unresolved placeholder"
    );
    let resource_path = out_dir.join("prplauncher.rc");
    std::fs::write(&resource_path, rc).expect("Could not generate Windows resource script");

    winresource::WindowsResource::new()
        .set_resource_file(
            resource_path
                .to_str()
                .expect("Windows resource path is not valid UTF-8"),
        )
        .compile()
        .expect("Failed to compile Windows executable resources");
}

#[cfg(windows)]
fn windows_version_parts(version: &str) -> String {
    let core = version.split(['-', '+']).next().unwrap_or(version);
    let mut parts = core.split('.').map(|part| {
        part.parse::<u16>()
            .expect("Cargo package version has an invalid Windows version component")
    });
    let major = parts
        .next()
        .expect("Cargo version is missing major version");
    let minor = parts
        .next()
        .expect("Cargo version is missing minor version");
    let patch = parts
        .next()
        .expect("Cargo version is missing patch version");
    assert!(
        parts.next().is_none(),
        "Cargo version has too many components"
    );
    format!("{major},{minor},{patch},0")
}

/// Scans `src/lang/*.json` and embeds every language file into the binary so
/// that adding a new language only requires dropping a JSON file into the
/// folder and rebuilding.
fn generate_language_table() {
    let manifest_dir = PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR").expect("Cargo did not set CARGO_MANIFEST_DIR"),
    );
    let lang_dir = manifest_dir.join("src").join("lang");
    println!("cargo:rerun-if-changed={}", lang_dir.display());

    let entries = std::fs::read_dir(&lang_dir).unwrap_or_else(|error| {
        panic!(
            "Could not read language folder {}: {error}",
            lang_dir.display()
        )
    });
    let mut languages: Vec<(String, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) else {
            continue;
        };
        let id = stem.to_owned();
        languages.push((id, path));
    }
    languages.sort_by(|left, right| left.0.cmp(&right.0));
    assert!(
        !languages.is_empty(),
        "No language files were found in {}",
        lang_dir.display()
    );

    let mut generated =
        String::from("pub(crate) static EMBEDDED_LANGUAGES: &[(&str, &str)] = &[\n");
    for (id, path) in &languages {
        println!("cargo:rerun-if-changed={}", path.display());
        let path_text = path.to_string_lossy().replace('\\', "/");
        assert!(
            !path_text.contains("\"#"),
            "Unsupported characters in language file path: {path_text}"
        );
        generated.push_str(&format!(
            "    ({id:?}, include_str!(r#\"{path_text}\"#)),\n"
        ));
    }
    generated.push_str("];\n");

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo did not set OUT_DIR"));
    std::fs::write(out_dir.join("languages.rs"), generated)
        .expect("Could not write the generated language table");
}
