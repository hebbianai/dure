fn main() {
    let mut attributes = tauri_build::Attributes::new();
    // On Android the app answers the barcode scanner's commands itself
    // (`QrScannerPlugin.kt`, #2869), so their permissions are declared here for
    // the `pairing-camera` capability; on the iPhone the plugin declares them.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        attributes = attributes.plugin(
            "barcode-scanner",
            tauri_build::InlinedPlugin::new().commands(&[
                "check_permissions",
                "request_permissions",
                "scan",
                "cancel",
            ]),
        );
    }
    if let Err(error) = tauri_build::try_build(attributes) {
        println!("{error:#}");
        std::process::exit(1);
    }
}
