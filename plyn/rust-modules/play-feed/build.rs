use std::{env, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=src/surround.c");
    println!("cargo:rerun-if-env-changed=TV_CC");
    let arm = env::var("CARGO_CFG_TARGET_ARCH").unwrap() == "arm";
    let cc = if arm { env::var("TV_CC").expect("TV_CC") } else { "cc".into() };
    let ar = env::var("AR_armv7_unknown_linux_gnueabi").ok().filter(|_| arm).unwrap_or_else(|| "ar".into());
    let prefix = if arm { "ffmpeg-prefix" } else { "ffmpeg-prefix-host" };
    let out = env::var("OUT_DIR").unwrap();
    let obj = format!("{out}/surround.o");
    assert!(Command::new(cc).args(["-O2", "-DLUGE_BUNDLED", "-fPIC", "-c", "src/surround.c", "-o", &obj])
        .arg(format!("-I../../vendor/{prefix}/include")).status().unwrap().success());
    assert!(Command::new(ar).args(["crs", &format!("{out}/libsurround.a"), &obj]).status().unwrap().success());
    println!("cargo:rustc-link-search=native={out}");
    println!("cargo:rustc-link-lib=static=surround");
}
