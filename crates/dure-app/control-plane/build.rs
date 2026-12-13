//! On macOS, names the backend to the system as "Dure", so that the prompt
//! it shows reads "Dure is trying to …" and not its file name (#1799). A
//! program outside an app bundle takes that name from an Info.plist in its
//! own `__TEXT,__info_plist` section. The plist has no bundle identifier,
//! so code signing keeps naming the program by its file.

fn main() {
    const PLIST: &str = "resources/Info.plist";
    println!("cargo:rerun-if-changed={PLIST}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("cargo names the package's folder");
    let plist = std::path::Path::new(&manifest).join(PLIST);
    println!(
        "cargo:rustc-link-arg-bin=dure-control-plane=-Wl,-sectcreate,__TEXT,__info_plist,{}",
        plist.display()
    );
}
