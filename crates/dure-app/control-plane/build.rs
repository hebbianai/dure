//! On macOS, names the backend to the system as "Dure", so that the prompt
//! it shows reads "Dure is trying to …" and not its file name (#1799). A
//! program outside an app bundle takes that name from an Info.plist in its
//! own `__TEXT,__info_plist` section. The plist has no bundle identifier,
//! so code signing keeps naming the program by its file.
//!
//! On Linux with the system linker, compresses the debug sections a debug
//! build keeps inside the backend's executable: its line tables take about
//! a quarter of the room that way, under the bound the backend holds its
//! own executable to (#1578). Debuggers and Rust's backtraces read them
//! compressed, so files and lines are still named.

fn main() {
    const PLIST: &str = "resources/Info.plist";
    println!("cargo:rerun-if-changed={PLIST}");
    let target = |key: &str| std::env::var(key).unwrap_or_default();
    if target("CARGO_CFG_TARGET_OS") == "linux" && target("CARGO_CFG_TARGET_ENV") == "gnu" {
        println!("cargo:rustc-link-arg-bin=dure-control-plane=-Wl,--compress-debug-sections=zlib");
        return;
    }
    if target("CARGO_CFG_TARGET_OS") != "macos" {
        return;
    }
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("cargo names the package's folder");
    let plist = std::path::Path::new(&manifest).join(PLIST);
    println!(
        "cargo:rustc-link-arg-bin=dure-control-plane=-Wl,-sectcreate,__TEXT,__info_plist,{}",
        plist.display()
    );
}
