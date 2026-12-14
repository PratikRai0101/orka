use std::{env, path::PathBuf, process::Command};

fn main() {
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let target_os = env::var("CARGO_CFG_TARGET_OS");
    let bridge = "/usr/bin/orka";
    if target_os.as_deref() == Ok("linux") {
        println!("cargo:rustc-env=ORKA_LINUX_PLUGIN_BRIDGE={bridge}");
    }
    // Neither Windows nor the engine has a bundled connector, so their builds
    // do not need Node.js or archive tools.
    if cfg!(feature = "desktop") && target_os.as_deref() != Ok("windows") {
        let repository = manifest_dir.join("../../..");
        let plugin = repository.join("plugins/orka");
        let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
        for input in [
            plugin.clone(),
            repository.join("LICENSE"),
            repository.join("licenses/Orka-MIT.txt"),
        ] {
            println!("cargo:rerun-if-changed={}", input.display());
        }
        let mut package = Command::new("node");
        package
            .arg(plugin.join("scripts/package.mjs"))
            .arg(out_dir.join("orka-plugin.zip"));
        if target_os.as_deref() == Ok("linux") {
            package.arg(bridge);
        }
        let status = package
            .status()
            .expect("Node.js is required to build the bundled Orka plugin");
        assert!(status.success(), "Bundled Orka plugin packaging failed");
    }

    #[cfg(feature = "desktop")]
    tauri_build::build();
    println!("cargo:rerun-if-changed=icons");
}
