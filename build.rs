//! Compiles assets/app.rc (icon + version info) into the executable.
//!
//! The GNU toolchain uses windres; MSVC uses rc.exe. If neither is found the build
//! still succeeds - you just get the default executable icon.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    if !env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let obj = out_dir.join("app_res.o");

    let Some(windres) = find_windres() else {
        println!("cargo:warning=windres not found - building without the app icon");
        return;
    };

    let status = Command::new(&windres)
        .args(["-I", "assets", "-O", "coff", "assets/app.rc"])
        .arg(&obj)
        .status();

    match status {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg={}", obj.display()),
        Ok(s) => println!("cargo:warning=windres failed ({s}) - building without the app icon"),
        Err(e) => println!("cargo:warning=could not run {}: {e}", windres.display()),
    }
}

/// windres from PATH first, then next to the linker configured in .cargo/config.toml,
/// then the usual winget install location.
fn find_windres() -> Option<PathBuf> {
    if Command::new("windres").arg("--version").status().is_ok() {
        return Some(PathBuf::from("windres"));
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(linker) = env::var("CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER") {
        if let Some(dir) = Path::new(&linker).parent() {
            candidates.push(dir.join("windres.exe"));
        }
    }
    if let Ok(local) = env::var("LOCALAPPDATA") {
        let packages = Path::new(&local).join("Microsoft/WinGet/Packages");
        if let Ok(entries) = std::fs::read_dir(&packages) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if name.to_string_lossy().starts_with("BrechtSanders.WinLibs") {
                    candidates.push(entry.path().join("mingw64/bin/windres.exe"));
                }
            }
        }
    }
    candidates.into_iter().find(|p| p.exists())
}
