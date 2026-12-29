use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    generate_language_table();

    println!("cargo:rerun-if-changed=prplauncher.rc");
    println!("cargo:rerun-if-changed=src/icons/icon.ico");
    println!("cargo:rerun-if-env-changed=WINDRES");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "gnu" {
        return;
    }

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo did not set OUT_DIR"));
    let object = out_dir.join("prplauncher-icon.o");
    let windres = env::var_os("WINDRES").unwrap_or_else(|| "windres".into());
    let status = Command::new(&windres)
        .args([
            "-i",
            "prplauncher.rc",
            "-o",
            object.to_string_lossy().as_ref(),
            "-O",
            "coff",
        ])
        .status()
        .unwrap_or_else(|error| panic!("Could not run windres for the launcher icon: {error}"));
    if !status.success() {
        panic!("windres failed while embedding src/icons/icon.ico");
    }
    println!("cargo:rustc-link-arg={}", object.display());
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
