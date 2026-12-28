//! The host link lines of the player's drawing library (SDL2, SDL2_ttf, GL, nanosvg), from its own file.
#[path = "plyn/rust-modules/build_support/host_link.rs"]
mod host_link;
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("arm") { return arm() }
    host_link::emit(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("plyn"));
}

/// The television: its SDK's libraries, and nanosvg made with its compiler (build-tv.sh sets TV_CC).
fn arm() {
    let out = std::env::var("OUT_DIR").unwrap();
    let cc = std::env::var("TV_CC").expect("TV_CC");
    // `getauxval`: Rust's start asks for it and the TV's C library is older; the player's own stand-in.
    for (src, obj) in [("plyn/src/svg.c", "svg.o"), ("plyn/src/compat/getauxval.c", "auxv.o")] {
        let ok = std::process::Command::new(&cc).args(["-c", src, "-O2", "-fPIC", "-Iplyn/src", "-Iplyn/vendor/nanosvg", "-o"]).arg(format!("{out}/{obj}")).status().unwrap().success();
        assert!(ok, "{src}");
    }
    println!("cargo:rustc-link-arg-bins={out}/auxv.o");
    for a in [&*format!("{out}/svg.o"), "-lSDL2", "-lSDL2_ttf", "-lGLESv2", "-lm", "-Wl,--allow-shlib-undefined"] { println!("cargo:rustc-link-arg-bin=native-home={a}") }
}
