use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rustc-check-cfg=cfg(keycap_bundled)");
    println!("cargo:rerun-if-env-changed=KEYCAP_BUNDLED_SERVICE");
    if env::var("KEYCAP_BUNDLED_SERVICE").as_deref() == Ok("1") {
        println!("cargo:rustc-cfg=keycap_bundled");
    }
    assert_eq!(
        env::var("HOST"),
        env::var("TARGET"),
        "build the managed helper on the target OS"
    );
    println!("cargo:rerun-if-changed=service");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("keycap-service");
    let status = Command::new("go")
        .current_dir("service")
        .args([
            "build",
            "-tags=production",
            "-mod=readonly",
            "-trimpath",
            "-o",
        ])
        .arg(&out)
        .arg(".")
        .status()
        .expect("install Go to build the managed Keybase service");
    assert!(status.success(), "could not build keycap-service");
    let catalog = Command::new(&out)
        .arg("emoji-catalog")
        .output()
        .expect("run keycap-service");
    assert!(catalog.status.success(), "could not export emoji catalog");
    std::fs::write(out.with_file_name("emoji.tsv"), catalog.stdout).unwrap();
}
