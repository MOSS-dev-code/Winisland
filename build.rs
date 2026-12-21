// Modified by MOSS-dev-code, 2026-12;
fn main() {
    println!("cargo:rerun-if-env-changed=WINISLAND_BUILD_NUMBER");
    let build_number = std::env::var("WINISLAND_BUILD_NUMBER")
        .ok()
        .filter(|value| value.parse::<u64>().is_ok())
        .unwrap_or_else(|| "0".to_string());
    println!("cargo:rustc-env=WINISLAND_BUILD_NUMBER={build_number}");

    if std::env::var("CARGO_CFG_TARGET_OS").unwrap() == "windows" {
        copy_computer_use_helper();
        copy_bundled_speech_models();
        println!("cargo:rerun-if-env-changed=WINISLAND_PACKAGE_CHANNEL");
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            println!("cargo:rustc-link-arg=/EXPORT:RTSSHooksCompatibility,DATA");
        }

        let mut res = winres::WindowsResource::new();

        let icon_path = "resources/icon-dark.ico";
        if std::path::Path::new(icon_path).exists() {
            res.set_icon(icon_path);
        } else {
            println!(
                "cargo:warning=Icon file not found: {icon_path}, executable will use default icon"
            );
        }

        res.set("CompanyName", "Eatgrapes");
        res.set("FileDescription", "WinIsland");
        res.set("ProductName", "WinIsland");
        res.set("LegalCopyright", "Copyright (c) Eatgrapes");

        let package = package_identity();
        let manifest = format!(
            include_str!("resources/WinIsland.manifest"),
            package_name = package.name
        );
        res.set_manifest(&manifest);
        res.compile().unwrap();
    }
}

fn copy_bundled_speech_models() {
    let source = std::path::Path::new("resources/lingosoul/models");
    if !source.is_dir() {
        return;
    }
    let Ok(out_dir) = std::env::var("OUT_DIR") else {
        return;
    };
    let profile = std::env::var("PROFILE").unwrap_or_default();
    let Some(profile_dir) = std::path::Path::new(&out_dir)
        .ancestors()
        .find(|path| path.file_name().and_then(|name| name.to_str()) == Some(profile.as_str()))
    else {
        return;
    };
    let destination = profile_dir
        .join("resources")
        .join("lingosoul")
        .join("models");
    println!("cargo:rerun-if-changed={}", source.display());
    if let Err(error) = copy_changed_files(source, &destination) {
        println!("cargo:warning=Cannot copy the bundled speech models: {error}");
    }
}

fn copy_changed_files(
    source: &std::path::Path,
    destination: &std::path::Path,
) -> std::io::Result<()> {
    std::fs::create_dir_all(destination)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let path = entry.path();
        let target = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_changed_files(&path, &target)?;
        } else if entry.file_type()?.is_file() {
            let source_len = entry.metadata()?.len();
            let matches =
                std::fs::metadata(&target).is_ok_and(|metadata| metadata.len() == source_len);
            if !matches {
                std::fs::copy(&path, &target)?;
            }
        }
    }
    Ok(())
}

fn copy_computer_use_helper() {
    let Ok(out_dir) = std::env::var("OUT_DIR") else {
        return;
    };
    let profile = std::env::var("PROFILE").unwrap_or_default();
    let Some(profile_dir) = std::path::Path::new(&out_dir)
        .ancestors()
        .find(|path| path.file_name().and_then(|name| name.to_str()) == Some(profile.as_str()))
    else {
        return;
    };
    for (source, destination) in [
        (
            std::path::Path::new("resources/cua/win-x64"),
            profile_dir.join("cua").join("win-x64"),
        ),
        (
            std::path::Path::new("resources/cua-animator/win32-x64"),
            profile_dir.join("cua-animator").join("win32-x64"),
        ),
    ] {
        if !source.is_dir() {
            continue;
        }
        println!("cargo:rerun-if-changed={}", source.display());
        if let Err(error) = copy_directory(source, &destination) {
            println!("cargo:warning=Cannot copy a Computer Use component: {error}");
        }
    }
}

fn copy_directory(source: &std::path::Path, destination: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(destination)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let path = entry.path();
        let target = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_directory(&path, &target)?;
        } else if entry.file_type()?.is_file() {
            std::fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

struct PackageIdentity {
    name: &'static str,
}

fn package_identity() -> PackageIdentity {
    match std::env::var("WINISLAND_PACKAGE_CHANNEL").as_deref() {
        Ok("nightly" | "stable") => PackageIdentity {
            name: "Eatgrapes.WinIsland",
        },
        _ => PackageIdentity {
            name: "Eatgrapes.WinIsland.Dev",
        },
    }
}
