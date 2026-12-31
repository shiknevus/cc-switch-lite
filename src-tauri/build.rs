// Export only the four native menu strings instead of embedding all
// renderer translations a second time in the executable.
fn build_tray_labels() {
    let mut labels = Vec::new();
    for lang in ["zh", "zh-TW", "en", "ja"] {
        let file = format!("../src/i18n/locales/{lang}.json");
        println!("cargo:rerun-if-changed={file}");
        let content = std::fs::read(&file).expect("read locale");
        let locale: serde_json::Value = serde_json::from_slice(&content).expect("parse locale");
        let entries = ["show", "toggle", "sync", "quit"].map(|key| {
            locale["tray"][key]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| panic!("missing tray.{key} in {file}"))
                .to_owned()
        });
        labels.push((lang, entries));
    }
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    std::fs::write(out.join("tray_labels.rs"), format!("{labels:?}")).expect("write tray labels");
}

fn main() {
    tauri_build::build();
    build_tray_labels();

    // Tauri passes the generated resource object to binaries only. The library
    // test harness needs the same Common Controls manifest on MinGW.
    if std::env::var("TARGET").is_ok_and(|target| target.ends_with("-windows-gnu")) {
        let out = std::env::var("OUT_DIR").expect("missing OUT_DIR");
        println!("cargo:rustc-link-search=native={out}");
    }

    #[cfg(all(target_os = "windows", target_env = "msvc"))]
    {
        let manifest_path = std::path::PathBuf::from(
            std::env::var("CARGO_MANIFEST_DIR").expect("missing CARGO_MANIFEST_DIR"),
        )
        .join("common-controls.manifest");
        let manifest_arg = format!("/MANIFESTINPUT:{}", manifest_path.display());

        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg={}", manifest_arg);
        println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
        println!("cargo:rerun-if-changed={}", manifest_path.display());
    }
}
