//! End only the process generation recorded by the fixture.
use hmux_client::{
    LocalProcessGenerationStatus, ProcessDescriptor, probe_local_process_generation,
};

pub fn live(process: &ProcessDescriptor) -> bool {
    probe_local_process_generation(process).unwrap() == LocalProcessGenerationStatus::Live
}

#[cfg(windows)]
pub fn end(process: &ProcessDescriptor) {
    if probe_local_process_generation(process).ok() == Some(LocalProcessGenerationStatus::Live) {
        let _ = std::process::Command::new("taskkill.exe")
            .args(["/F", "/PID", &process.process_id.to_string()])
            .output();
    }
}
