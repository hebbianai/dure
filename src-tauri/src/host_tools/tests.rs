use super::*;
use std::net::TcpListener;
use std::sync::{Arc, MutexGuard};

pub(crate) const TRIPLE: &str = "x86_64-unknown-linux-musl";
/// Not this app's: an update can put another version's list on the disk.
const VERSION: &str = "98.7.65";
const PROGRAMS: [(&str, &[u8]); 3] = [
    ("dure-git-checkout-helper", b"helper"),
    ("hmux", b"the hmux program"),
    ("hmux-runtime", b"the runtime"),
];

/// The download's turn is the process's, so these tests take one each.
pub(crate) fn alone() -> MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn archive(programs: &[(&str, &[u8])]) -> Vec<u8> {
    let gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(gzip);
    for (name, bytes) in programs {
        let mut header = tar::Header::new_ustar();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o755);
        tar.append_data(&mut header, format!("host-tools/{name}"), *bytes)
            .unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

/// A release that answers each request with the next of `answers`, then stops,
/// and the paths it was asked for.
pub(crate) fn release(answers: Vec<(&'static str, Vec<u8>)>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let paths = Arc::clone(&asked);
    std::thread::spawn(move || {
        for (status, body) in answers {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let request = String::from_utf8(request).unwrap();
            let path = request.split(' ').nth(1).unwrap().to_string();
            paths.lock().unwrap().push(path);
            let head = format!(
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&body).unwrap();
        }
    });
    (base, asked)
}

pub(crate) struct App {
    _root: tempfile::TempDir,
    pub(crate) tools: HostTools,
    said: Arc<Mutex<Vec<Download>>>,
}

impl App {
    fn folder(&self) -> PathBuf {
        self.tools.kept.join(VERSION).join(TRIPLE)
    }

    /// Puts `version`'s list on the disk, as packaging or an app update does.
    pub(crate) fn list(&self, version: &str, programs: &[(&str, &[u8])]) {
        let list = self.tools.resources.join("hmux-remote").join(TRIPLE);
        std::fs::create_dir_all(&list).unwrap();
        let files: serde_json::Map<_, _> = programs
            .iter()
            .map(|(name, bytes)| {
                let listed = serde_json::json!({"size": bytes.len(), "sha256": sha256_hex(bytes)});
                (name.to_string(), listed)
            })
            .collect();
        std::fs::write(
            list.join("download.json"),
            serde_json::json!({"schemaVersion": 1, "version": version, "files": files}).to_string(),
        )
        .unwrap();
    }
}

fn options() -> crate::ssh::SshOptions {
    serde_json::from_value(serde_json::json!({"host": "box", "user": "dev"})).unwrap()
}

pub(crate) fn app(releases: String) -> App {
    let root = tempfile::tempdir().unwrap();
    let said = Arc::new(Mutex::new(Vec::new()));
    let heard = Arc::clone(&said);
    let mut tools = HostTools::new(
        root.path(),
        root.path().join("cache/host-tools"),
        &options(),
        move |download| heard.lock().unwrap().push(download),
    );
    tools.releases = releases;
    let app = App {
        _root: root,
        tools,
        said,
    };
    app.list(VERSION, &PROGRAMS);
    app
}

#[test]
fn a_listed_program_comes_from_its_lists_release_once() {
    assert_ne!(VERSION, env!("CARGO_PKG_VERSION"));
    let _alone = alone();
    let (base, asked) = release(vec![("200 OK", archive(&PROGRAMS))]);
    let app = app(base);
    // The digest needs no download.
    let digest = app.tools.digest(TRIPLE, HostTool::Hmux).unwrap();
    assert_eq!(digest, sha256_hex(b"the hmux program"));
    assert!(asked.lock().unwrap().is_empty());

    assert_eq!(
        app.tools.read(TRIPLE, HostTool::Hmux).unwrap(),
        b"the hmux program"
    );
    assert_eq!(
        app.tools.read(TRIPLE, HostTool::HmuxRuntime).unwrap(),
        b"the runtime"
    );
    assert_eq!(
        app.tools.read(TRIPLE, HostTool::CheckoutHelper).unwrap(),
        b"helper"
    );
    assert_eq!(
        *asked.lock().unwrap(),
        [format!(
            "/v{VERSION}/Dure_host-tools_{VERSION}_{TRIPLE}.tar.gz"
        )]
    );
    let said = app.said.lock().unwrap();
    assert_eq!(
        (said[0].host.as_str(), said[0].port, said[0].user.as_str()),
        ("box", 22, "dev")
    );
    assert!(!said[0].done);
    assert!(said.last().unwrap().done);
}

#[test]
fn a_kept_program_with_other_bytes_is_downloaded_again() {
    let _alone = alone();
    let (base, asked) = release(vec![
        ("200 OK", archive(&PROGRAMS)),
        ("200 OK", archive(&PROGRAMS)),
    ]);
    let app = app(base);
    app.tools.read(TRIPLE, HostTool::Hmux).unwrap();
    std::fs::write(app.folder().join("hmux"), b"THE HMUX PROGRAM").unwrap();
    assert_eq!(
        app.tools.read(TRIPLE, HostTool::Hmux).unwrap(),
        b"the hmux program"
    );
    assert_eq!(asked.lock().unwrap().len(), 2);
}

#[test]
fn an_archive_with_anything_else_is_refused_and_not_kept() {
    let _alone = alone();
    let mut changed = PROGRAMS;
    changed[1].1 = b"THE HMUX PROGRAM";
    let mut longer = PROGRAMS;
    longer[1].1 = b"the hmux program and more";
    let more = [&PROGRAMS[..], &[("other", b"x")]].concat();
    for programs in [&changed[..], &longer[..], &PROGRAMS[..2], &more[..]] {
        let (base, _) = release(vec![("200 OK", archive(programs))]);
        let app = app(base);
        let error = app.tools.read(TRIPLE, HostTool::HmuxRuntime).unwrap_err();
        assert!(error.starts_with("host_tools_wrong: "), "{error}");
        assert!(!app.folder().exists());
        assert_eq!(
            app.said.lock().unwrap().last().unwrap().error.as_ref(),
            Some(&error)
        );
    }
}

#[test]
fn an_unreachable_release_says_so_and_the_next_try_downloads() {
    let _alone = alone();
    let (base, _) = release(vec![
        ("503 Service Unavailable", Vec::new()),
        ("200 OK", archive(&PROGRAMS)),
    ]);
    let app = app(base);
    let error = app.tools.read(TRIPLE, HostTool::Hmux).unwrap_err();
    assert!(error.starts_with("host_tools_unreachable: "), "{error}");
    assert!(!error.contains("http://"), "{error}");
    assert!(app.tools.read(TRIPLE, HostTool::Hmux).is_ok());
}

#[test]
fn another_platforms_download_is_not_waited_for() {
    let _alone = alone();
    let (base, _) = release(vec![("200 OK", archive(&PROGRAMS))]);
    let app = app(base);
    let other = Arc::clone(
        lock(&TURNS)
            .entry("aarch64-apple-darwin".into())
            .or_default(),
    );
    let _under_way = lock(&other.failed);
    assert!(app.tools.read(TRIPLE, HostTool::Hmux).is_ok());
}

#[test]
fn a_host_that_has_its_tools_has_nothing_left_to_say() {
    let _alone = alone();
    let (base, _) = release(vec![("503 Service Unavailable", Vec::new())]);
    let app = app(base);
    app.tools.read(TRIPLE, HostTool::Hmux).unwrap_err();
    assert!(!app.said.lock().unwrap().last().unwrap().done);
    app.tools.provided();
    let said = app.said.lock().unwrap();
    let last = said.last().unwrap();
    assert!(last.done && last.error.is_none());
    assert_eq!(last.host, "box");
}

#[test]
fn a_build_from_source_uses_the_programs_it_staged() {
    let _alone = alone();
    let app = app("http://127.0.0.1:9".into());
    let helper = HostTool::CheckoutHelper.staged(app.tools.resources.as_path(), TRIPLE);
    assert!(helper.ends_with(format!(
        "remote-git-checkout-helper/{TRIPLE}/dure-git-checkout-helper"
    )));
    std::fs::create_dir_all(helper.parent().unwrap()).unwrap();
    std::fs::write(&helper, b"staged helper").unwrap();
    assert_eq!(
        app.tools.read(TRIPLE, HostTool::CheckoutHelper).unwrap(),
        b"staged helper"
    );
    let staged = HostTool::Hmux.staged(app.tools.resources.as_path(), TRIPLE);
    std::fs::create_dir_all(staged.parent().unwrap()).unwrap();
    std::fs::write(&staged, b"staged").unwrap();
    assert_eq!(app.tools.read(TRIPLE, HostTool::Hmux).unwrap(), b"staged");
    assert_eq!(
        app.tools.digest(TRIPLE, HostTool::Hmux).unwrap(),
        sha256_hex(b"staged")
    );
    assert!(app.said.lock().unwrap().is_empty());
    let error = app
        .tools
        .read("aarch64-apple-darwin", HostTool::Hmux)
        .unwrap_err();
    assert!(
        error.contains("does not carry the tools for aarch64-apple-darwin"),
        "{error}"
    );
}

#[test]
fn a_list_with_anything_but_a_digest_is_refused_whole() {
    let _alone = alone();
    let app = app("http://127.0.0.1:9".into());
    let list = app
        .tools
        .resources
        .join("hmux-remote")
        .join(TRIPLE)
        .join("download.json");
    let good = std::fs::read_to_string(&list).unwrap();
    let digest = sha256_hex(b"the runtime");
    for bad in [
        digest.to_uppercase(),
        digest[1..].to_string(),
        format!("{}; id", &digest[..60]),
    ] {
        std::fs::write(&list, good.replace(&digest, &bad)).unwrap();
        // Also for a program whose own digest is right.
        let error = app.tools.digest(TRIPLE, HostTool::Hmux).unwrap_err();
        assert!(error.contains("is invalid"), "{error}");
    }
    for bad in [
        "",
        "1.2",
        "1.2.3.4",
        "1.2.3-beta",
        "1.2.",
        "../../x",
        "1.2.+3",
    ] {
        std::fs::write(&list, good.replace(VERSION, bad)).unwrap();
        let error = app.tools.digest(TRIPLE, HostTool::Hmux).unwrap_err();
        assert!(error.contains("is invalid"), "{bad}: {error}");
    }
}

#[test]
fn only_a_full_disk_is_called_one() {
    let full = not_written(std::io::ErrorKind::StorageFull.into());
    assert!(full.starts_with("host_tools_disk_full: "), "{full}");
    let refused = not_written(std::io::ErrorKind::PermissionDenied.into());
    assert_eq!(
        refused,
        "host_tools_not_kept: Dure couldn't keep the downloaded tools on this computer: permission denied"
    );
}

#[test]
fn only_the_listed_versions_tools_stay_on_disk() {
    let _alone = alone();
    let app = app("http://127.0.0.1:9".into());
    for version in ["0.0.1", VERSION] {
        std::fs::create_dir_all(app.tools.kept.join(version)).unwrap();
    }
    app.tools.forget_other_versions();
    assert!(!app.tools.kept.join("0.0.1").exists());
    assert!(app.tools.kept.join(VERSION).exists());
}
