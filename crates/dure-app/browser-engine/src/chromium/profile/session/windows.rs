//! A Windows process generation alone cannot prove that all writers exited.
use super::BrowserEngineError;
use hmux_client::ProcessDescriptor;
use std::process::{Child, Command};

pub(in crate::chromium) fn isolate(_: &mut Command) -> Result<(), BrowserEngineError> {
    Err(BrowserEngineError::platform_unavailable())
}

pub(super) fn boot_identity() -> Result<String, BrowserEngineError> {
    Err(BrowserEngineError::platform_unavailable())
}

pub(super) fn writer(_: &Child) -> Result<ProcessDescriptor, BrowserEngineError> {
    Err(BrowserEngineError::platform_unavailable())
}

pub(super) fn writers_retired(_: &ProcessDescriptor) -> Result<bool, BrowserEngineError> {
    Err(BrowserEngineError::platform_unavailable())
}
