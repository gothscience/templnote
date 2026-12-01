fn main() {
    zvec_rust_build::configure();
    stage_zvec_runtime_next_to_binary();
}

/// Stage `zvec_c_api.dll` beside the compiled executable.
///
/// `zvec_rust_build::configure()` already tries to do this, but version 0.8.1
/// derives the output directory by popping exactly three components from
/// `OUT_DIR`. Cargo 1.100 uses `build/<package>/<hash>/out` (four components),
/// so the helper copies the DLL into `target/<profile>/build/` instead of
/// `target/<profile>/`, and the executable then fails to start with
/// STATUS_DLL_NOT_FOUND (0xC0000135).
///
/// Locate the profile directory by walking up to the nearest directory named
/// `build` and use its parent, which works for both Cargo layouts.
fn stage_zvec_runtime_next_to_binary() {
    let Some(out_dir) = std::env::var_os("OUT_DIR") else {
        return;
    };
    let out_dir = std::path::Path::new(&out_dir);

    let Some(bin_dir) = out_dir.ancestors().find_map(|path| {
        let name = path.file_name().and_then(|name| name.to_str());
        if name == Some("build") {
            path.parent()
        } else {
            None
        }
    }) else {
        println!("cargo:warning=could not locate the target profile directory to stage zvec_c_api");
        return;
    };

    match zvec_rust_build::copy_runtime_libs_to(bin_dir) {
        Ok(copied) if !copied.is_empty() => {
            for path in copied {
                println!("cargo:warning=staged {}", path.display());
            }
        }
        Ok(_) => println!(
            "cargo:warning=zvec_c_api was not found; run from the executable directory may fail"
        ),
        Err(error) => println!("cargo:warning=failed to stage zvec_c_api: {error}"),
    }

    println!("cargo:rerun-if-changed=build.rs");
}
