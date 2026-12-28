use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=pidorclient.rc");
    println!("cargo:rerun-if-changed=src/icons/icon.ico");
    println!("cargo:rerun-if-env-changed=WINDRES");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "gnu" {
        return;
    }

    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo did not set OUT_DIR"));
    let object = out_dir.join("pidorclient-icon.o");
    let windres = env::var_os("WINDRES").unwrap_or_else(|| "windres".into());
    let status = Command::new(&windres)
        .args([
            "-i",
            "pidorclient.rc",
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
