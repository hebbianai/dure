//! On macOS, names the backend to the system as "Dure", so that the prompt
//! it shows reads "Dure is trying to …" and not its file name (#1799). A
//! program outside an app bundle takes that name from an Info.plist in its
//! own `__TEXT,__info_plist` section. The plist has no bundle identifier,
//! so code signing keeps naming the program by its file.
//!
//! On Linux with glibc, a debug build links its debug sections compressed.
//! A Linux debug build keeps them inside the executable, where they took
//! 45 MiB of the backend and now take 11, and the backend refuses an
//! executable over 256 MiB as its identity, its own included (#1578).
//! Backtraces still read them.
//!
//! On Windows, the main thread gets the 8 MiB of stack it has on macOS and
//! Linux. Windows gives 1 MiB, and a program that needs more ends without a
//! word.

fn main() {
    if cfg!(feature = "test-support") && std::env::var("PROFILE").as_deref() == Ok("release") {
        panic!("The control plane cannot be released with test-support");
    }

    const PLIST: &str = "resources/Info.plist";
    println!("cargo:rerun-if-changed={PLIST}");
    let target = |key: &str| std::env::var(format!("CARGO_CFG_TARGET_{key}"));
    if target("OS").as_deref() == Ok("linux")
        && target("ENV").as_deref() == Ok("gnu")
        && std::env::var("PROFILE").as_deref() == Ok("debug")
    {
        println!("cargo:rustc-link-arg=-Wl,--compress-debug-sections=zlib");
    }
    if target("ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/STACK:{}", 8 * 1024 * 1024);
    }
    if target("OS").as_deref() != Ok("macos") {
        return;
    }
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("cargo names the package's folder");
    let plist = std::path::Path::new(&manifest).join(PLIST);
    println!(
        "cargo:rustc-link-arg-bin=dure-control-plane=-Wl,-sectcreate,__TEXT,__info_plist,{}",
        plist.display()
    );
}
