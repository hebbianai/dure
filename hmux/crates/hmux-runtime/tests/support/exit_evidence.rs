//! Capture the exact generation before fixture teardown can remove the evidence.

use hmux_client::{LocalSessionCatalog, SessionDescriptor, SessionSelector};
use std::fmt::Write;
use std::fs;

pub fn report(catalog: &LocalSessionCatalog, expected: &SessionDescriptor) -> String {
    let mut report = format!("Host instance {}\n", expected.host_instance_id);
    for (role, process) in [
        ("Host", &expected.host_process),
        ("provider", &expected.provider_process),
    ] {
        let status = hmux_client::probe_local_process_generation(process);
        let _ = writeln!(report, "{role} {process:?} probe={status:?}");
        // The probe also calls an unreaped zombie absent. It can still pin
        // the provider session while the Host checks its descendants.
        #[cfg(target_os = "linux")]
        if matches!(
            hmux_client::local_process_generation_retained(process),
            Ok(true)
        ) {
            describe_process(&mut report, process.process_id);
        }
    }

    // The raw manifest contains the capability token. Only report the
    // lifecycle and generation the client actually read.
    let selector = SessionSelector::new(&expected.session_id, Some(expected.workspace_id.clone()));
    match catalog.find(&selector) {
        Ok(current) => {
            let _ = writeln!(
                report,
                "manifest={:?} same_generation={} Host={} provider={} exit={:?}",
                current.lifecycle,
                current.same_generation(expected),
                current.host_process.process_id,
                current.provider_process.process_id,
                current.exit
            );
        }
        Err(error) => {
            let _ = writeln!(report, "manifest unavailable: {error}");
        }
    }
    let log = catalog
        .discovery_root()
        .join(".diagnostics/runtime-v1/runtime.jsonl");
    match fs::read_to_string(log) {
        Ok(log) => {
            let events = log.lines().rev().filter_map(|line| {
                let mut record = serde_json::from_str::<serde_json::Value>(line).ok()?;
                if record["session"]["hostInstanceId"] != expected.host_instance_id {
                    return None;
                }
                let fields = record.as_object_mut()?;
                fields.remove("session");
                fields.remove("buildInfo");
                Some(record)
            });
            report.push_str("Host diagnostics (latest first)\n");
            for event in events.take(20) {
                let _ = writeln!(report, "{event}");
            }
        }
        Err(error) => {
            let _ = writeln!(report, "Host diagnostics unavailable: {error}");
        }
    }
    report
}

#[cfg(target_os = "linux")]
fn describe_process(report: &mut String, pid: u32) {
    let root = std::path::PathBuf::from(format!("/proc/{pid}"));
    let read = |path| fs::read_to_string(path).unwrap_or_else(|error| format!("<{error}>"));
    let status = read(root.join("status"));
    for line in status.lines().filter(|line| {
        [
            "State:", "PPid:", "NSpgid:", "NSsid:", "Sig", "ShdPnd:", "<",
        ]
        .iter()
        .any(|prefix| line.starts_with(prefix))
    }) {
        let _ = writeln!(report, "{line}");
    }
    // Some Linux kernels omit task/*/children. Include children of all
    // threads using the parent PID, without logging other processes' names.
    let children = hmux_client::local_process_ids().map(|ids| {
        ids.into_iter()
            .filter(|id| {
                fs::read_to_string(format!("/proc/{id}/stat"))
                    .ok()
                    .and_then(|stat| {
                        stat.rsplit_once(')')?
                            .1
                            .split_whitespace()
                            .nth(1)?
                            .parse::<u32>()
                            .ok()
                    })
                    == Some(pid)
            })
            .collect::<Vec<_>>()
    });
    let _ = writeln!(report, "children={children:?}");
    let entries = |name| fs::read_dir(root.join(name)).map(|dir| dir.flatten());
    let ptys = entries("fd").and_then(|fds| {
        let mut ptys = Vec::new();
        for fd in fds {
            let path = match fs::read_link(fd.path()) {
                Ok(path) => path,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            if path.starts_with("/dev/pts") || path == std::path::Path::new("/dev/ptmx") {
                let info = read(root.join("fdinfo").join(fd.file_name()));
                let index = info
                    .lines()
                    .find(|line| line.starts_with("tty-index:"))
                    .unwrap_or_default();
                ptys.push(format!("{:?}={path:?} {index}", fd.file_name()));
            }
        }
        Ok(ptys)
    });
    let _ = writeln!(report, "ptys={ptys:?}");
    let tasks = match entries("task") {
        Ok(tasks) => tasks,
        Err(error) => {
            let _ = writeln!(report, "threads unavailable: {error}");
            return;
        }
    };
    for task in tasks {
        let path = task.path();
        let _ = writeln!(
            report,
            "thread {:?} {} wchan={} stack={}",
            task.file_name(),
            read(path.join("comm")).trim(),
            read(path.join("wchan")).trim(),
            read(path.join("stack")).trim(),
        );
    }
}
