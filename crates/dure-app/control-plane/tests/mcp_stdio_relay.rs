// Load the relay from its normal source directory so its children resolve too.
#[path = "../src"]
mod source {
    // These tests don't run the command-line entry points.
    #[allow(dead_code)]
    pub(crate) mod mcp_stdio_relay;
}

mod mcp_stdio_relay {
    mod memory {
        mod tests;
    }
    mod tests;
}
