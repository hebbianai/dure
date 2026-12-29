// Only the reattach test needs the backend's conversation service.
#[path = "codex_connection_driver/driver.rs"]
mod driver;
pub(crate) use driver::ERROR_PREFIX;
pub use driver::{CodexConnectionDriverError, native, run_from_arguments};

#[cfg(test)]
mod driver_fixture;
#[cfg(test)]
mod tests;
