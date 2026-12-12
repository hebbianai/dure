//! `hmux process probe`: one exact OS process generation, never signaled.

use clap::Subcommand;
use hmux_client::{
    LocalProcessGenerationStatus, ProcessDescriptor, probe_local_process_generation,
};

#[derive(Debug, Subcommand)]
pub(crate) enum ProcessInspectionCommand {
    /// Report whether the exact pid + start-marker generation is still live.
    Probe {
        process_id: u32,
        start_marker: String,
    },
}

pub(crate) fn execute(
    command: ProcessInspectionCommand,
    json: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let ProcessInspectionCommand::Probe {
        process_id,
        start_marker,
    } = command;
    let process = ProcessDescriptor {
        process_id,
        start_marker,
    };
    let status = match probe_local_process_generation(&process)? {
        LocalProcessGenerationStatus::Live => "live",
        LocalProcessGenerationStatus::Absent => "absent",
    };
    if json {
        cli_println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "schemaVersion": 1,
                "process": process,
                "status": status,
            }))?
        )?;
    } else {
        cli_println!("{status}")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Command};
    use clap::Parser;

    #[test]
    fn exact_process_generation_probe_preserves_the_complete_marker() {
        let cli = Cli::try_parse_from([
            "hmux",
            "--json",
            "process",
            "probe",
            "4242",
            "4242-1700000000000",
        ])
        .unwrap();
        assert!(cli.json);
        let Command::Process {
            command:
                ProcessInspectionCommand::Probe {
                    process_id,
                    start_marker,
                },
        } = cli.command
        else {
            panic!("expected process probe")
        };
        assert_eq!(process_id, 4242);
        assert_eq!(start_marker, "4242-1700000000000");
    }
}
