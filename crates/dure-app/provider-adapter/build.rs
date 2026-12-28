//! Project shutdowns from the same catalog the clients and CLI ship.
//! Only the build needs Node. A remote backend can run on its own.
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=../../../cli/lib/contracts/provider-catalog.mjs");
    let output = Command::new("node")
        .args(["--input-type=module", "--eval", r#"
            import { PROVIDER_IDS, shutdownRefusal } from "../../../cli/lib/contracts/provider-catalog.mjs";
            const ended = {};
            for (const id of PROVIDER_IDS) {
                const refusal = shutdownRefusal(id);
                if (refusal) ended[id] = refusal.message;
            }
            process.stdout.write(JSON.stringify(ended));
        "#])
        .output()
        .expect("read the provider catalog with Node");
    assert!(
        output.status.success(),
        "provider catalog: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let shutdowns = String::from_utf8(output.stdout).expect("UTF-8 provider catalog");
    println!("cargo:rustc-env=DURE_PROVIDER_SHUTDOWNS={shutdowns}");
}
