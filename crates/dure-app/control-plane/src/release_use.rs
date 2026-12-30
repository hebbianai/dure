//! What still uses an installed Dure release, as far as the machine and Hmux
//! know: the processes that name the release's folder, and the Hmux builds this
//! user's sessions need. The CLI owns the installed releases
//! (`cli/lib/installed-releases.mjs`); it adds what records and settings name,
//! decides and removes.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::PathBuf;

use hebbian_process_sampler::processes_naming;
use hmux_client::{LocalSessionCatalog, SessionBuildUse, SessionBuilds, safe_build_id};
use serde::{Deserialize, Serialize};

/// A request names every installed release, and the Hmux roots the CLI found
/// in backend records.
const MAX_REQUEST_BYTES: u64 = 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    schema_version: u8,
    /// The releases' folder names under `versions/`. They come on standard
    /// input: as arguments, this process would name every one of them.
    releases: Vec<String>,
    /// Hmux discovery roots to read beside this environment's own.
    hmux_discovery_roots: Vec<PathBuf>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseUse {
    schema_version: u8,
    /// The processes that name each release.
    processes: BTreeMap<String, Vec<u32>>,
    /// The Hmux builds sessions need, and why.
    sessions: BTreeMap<String, BTreeSet<SessionBuildUse>>,
}

/// Answers the request on `input`. An error says what could not be read: the
/// use of every release is then unknown.
pub fn release_use(input: impl Read) -> Result<ReleaseUse, String> {
    let mut source = Vec::new();
    input
        .take(MAX_REQUEST_BYTES + 1)
        .read_to_end(&mut source)
        .map_err(|error| format!("cannot read the request: {error}"))?;
    if source.len() as u64 > MAX_REQUEST_BYTES {
        return Err("the request is too large".into());
    }
    let request: Request =
        serde_json::from_slice(&source).map_err(|error| format!("invalid request: {error}"))?;
    if request.schema_version != 1
        || !request
            .releases
            .iter()
            .all(|release| safe_build_id(release))
        || !request
            .hmux_discovery_roots
            .iter()
            .all(|root| root.is_absolute())
    {
        return Err("invalid request".into());
    }
    let catalog = LocalSessionCatalog::from_environment().map_err(|error| error.to_string())?;
    read(request, &catalog)
}

fn read(request: Request, catalog: &LocalSessionCatalog) -> Result<ReleaseUse, String> {
    // Before the sessions: a process that starts one and ends is then seen in
    // one of the two.
    let processes = processes_naming(&request.releases).map_err(|error| error.to_string())?;
    let mut sessions = needed_builds(catalog)?;
    let known: BTreeSet<PathBuf> = catalog
        .discovery_paths()
        .map(|root| root.to_path_buf())
        .collect();
    for root in request.hmux_discovery_roots {
        if !known.contains(&root) {
            for (build_id, uses) in needed_builds(&LocalSessionCatalog::new(root))? {
                sessions.entry(build_id).or_default().extend(uses);
            }
        }
    }
    Ok(ReleaseUse {
        schema_version: 1,
        processes,
        sessions,
    })
}

fn needed_builds(
    catalog: &LocalSessionCatalog,
) -> Result<BTreeMap<String, BTreeSet<SessionBuildUse>>, String> {
    Ok(SessionBuilds::read(catalog)
        .map_err(|error| error.to_string())?
        .iter()
        .map(|(build_id, uses)| (build_id.to_owned(), uses.clone()))
        .collect())
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    fn refused(request: &str) -> String {
        release_use(request.as_bytes()).unwrap_err()
    }

    #[test]
    fn a_request_that_is_not_understood_is_refused() {
        for request in [
            "",
            "{}",
            r#"{"schemaVersion":2,"releases":[],"hmuxDiscoveryRoots":[]}"#,
            r#"{"schemaVersion":1,"releases":["../x"],"hmuxDiscoveryRoots":[]}"#,
            r#"{"schemaVersion":1,"releases":[],"hmuxDiscoveryRoots":["relative"]}"#,
            r#"{"schemaVersion":1,"releases":[],"hmuxDiscoveryRoots":[],"more":1}"#,
        ] {
            assert!(refused(request).contains("invalid request"), "{request}");
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn the_processes_that_name_a_release_are_answered_by_release() {
        use std::time::{Duration, Instant};

        let roots = tempfile::tempdir().unwrap();
        let [own, recorded] = ["own", "recorded"].map(|name| roots.path().join(name));
        let named = format!("0.2.1+{}", std::process::id());
        // By an argument, as macOS hides the environment of its own programs.
        let mut running = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                "read _",
                &format!("/install/versions/{named}/commands"),
            ])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();

        let catalog = LocalSessionCatalog::new(own);
        let request = || Request {
            schema_version: 1,
            releases: vec![named.clone(), "0.2.2+nobody".into()],
            hmux_discovery_roots: vec![recorded.clone()],
        };

        // The process table can show the shell before it shows its arguments.
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut answer = read(request(), &catalog);
        while let Ok(usage) = &answer {
            let seen = usage
                .processes
                .get(&named)
                .is_some_and(|pids| pids.contains(&running.id()));
            if seen || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
            answer = read(request(), &catalog);
        }
        running.kill().unwrap();
        running.wait().unwrap();

        assert_eq!(
            serde_json::to_value(answer.unwrap()).unwrap(),
            serde_json::json!({
                "schemaVersion": 1,
                "processes": { named: [running.id()] },
                "sessions": {},
            })
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_discovery_root_that_cannot_be_read_leaves_the_use_unknown() {
        let folder = tempfile::tempdir().unwrap();
        let link = folder.path().join("linked-root");
        std::os::unix::fs::symlink(folder.path().join("not-mounted"), &link).unwrap();

        let error = refused(&format!(
            r#"{{"schemaVersion":1,"releases":[],"hmuxDiscoveryRoots":["{}"]}}"#,
            link.display()
        ));

        assert!(error.contains("cannot be read"), "{error}");
    }
}
