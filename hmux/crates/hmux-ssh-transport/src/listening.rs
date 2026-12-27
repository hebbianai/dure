//! The TCP ports a Host user's own processes listen on: what a forward can
//! reach there.
//!
//! `listening.sh` runs on the Host under `sh -s` and prints facts. This module
//! reads them and keeps only listening sockets of the user the script ran as,
//! whatever else the output carries: never another user's ports.

use crate::error::SshTransportError;
use crate::exec::{ExecBudget, execute_bounded_with_input_over_ssh};
use crate::session::SshExecConfig;
use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

/// The listing script, written to `sh -s` on the Host. A script on stdin is
/// read by `sh` itself, so the Host user's login shell never parses it.
const LISTING_SCRIPT: &str = include_str!("listening.sh");
const LISTING_COMMAND: &str = "sh -s";
/// A process name is the Host's to choose; this is what a row shows of it.
const MAX_PROCESS_NAME_CHARS: usize = 64;

/// One TCP port that the user's processes listen on.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListeningPort {
    pub port: u16,
    /// Every local address a socket listens on this port at, in order.
    pub addresses: Vec<IpAddr>,
    /// The process holding it, where the Host says.
    pub process: Option<ListeningProcess>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListeningProcess {
    pub pid: u32,
    pub name: String,
}

impl ListeningPort {
    /// The address the Host's SSH server connects to for this port: its own
    /// loopback when a socket listens there or on every address, otherwise
    /// the one address a socket listens at.
    #[must_use]
    pub fn forward_address(&self) -> IpAddr {
        self.addresses
            .iter()
            .map(|address| match address {
                IpAddr::V4(any) if any.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
                IpAddr::V6(any) if any.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
                other => *other,
            })
            .min_by_key(|address| match address {
                IpAddr::V4(Ipv4Addr::LOCALHOST) => 0,
                IpAddr::V6(v6) if *v6 == Ipv6Addr::LOCALHOST => 1,
                other if other.is_loopback() => 2,
                _ => 3,
            })
            .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST))
    }
}

/// Lists the TCP ports the SSH user's own processes listen on, by port.
pub fn list_listening_ports_over_ssh(
    mut config: SshExecConfig,
    timeout: Duration,
) -> Result<Vec<ListeningPort>, SshTransportError> {
    config.command = LISTING_COMMAND.to_string();
    config.connect_timeout = config.connect_timeout.min(timeout);
    let output = execute_bounded_with_input_over_ssh(
        config,
        LISTING_SCRIPT.as_bytes(),
        ExecBudget::lasting(timeout),
    )?;
    if output.exit_status != 0 {
        return Err(SshTransportError::PortsUnlisted {
            detail: format!(
                "the listing exited {}: {}",
                output.exit_status,
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        });
    }
    parse_listening_ports(&String::from_utf8_lossy(&output.stdout))
        .map_err(|detail| SshTransportError::PortsUnlisted { detail })
}

#[derive(Clone, Copy)]
enum Family {
    V4,
    V6,
}

enum Section {
    Preamble,
    ProcTable(Family),
    Owners,
    Lsof,
}

/// A listening socket, before sockets are grouped by port.
struct Socket {
    port: u16,
    address: IpAddr,
    inode: Option<u64>,
    process: Option<ListeningProcess>,
}

/// Reads what `listening.sh` printed.
///
/// # Errors
/// Output that is not a complete listing, or a Host where neither source the
/// script reads exists.
pub fn parse_listening_ports(output: &str) -> Result<Vec<ListeningPort>, String> {
    let mut lines = output.lines();
    if lines.next() != Some("@dure ports 1") {
        return Err("the Host did not answer with a ports listing".to_string());
    }
    let mut uid = None;
    let mut section = Section::Preamble;
    let mut listed = false;
    let mut ended = false;
    let mut sockets = Vec::new();
    let mut owners = HashMap::new();
    let mut lsof = LsofRecord::default();
    for line in lines {
        if let Some(marker) = line.strip_prefix("@dure ") {
            section = match marker {
                "tcp" => Section::ProcTable(Family::V4),
                "tcp6" => Section::ProcTable(Family::V6),
                "owners" => Section::Owners,
                "lsof" => Section::Lsof,
                "end" => {
                    ended = true;
                    break;
                }
                _ => match marker.strip_prefix("uid ").map(str::parse::<u32>) {
                    Some(Ok(value)) => {
                        uid = Some(value);
                        section
                    }
                    _ => return Err(format!("the ports listing has an unknown line: {marker}")),
                },
            };
            listed |= matches!(section, Section::ProcTable(_) | Section::Lsof);
            continue;
        }
        match section {
            Section::Preamble => {}
            Section::ProcTable(family) => {
                let uid = uid.ok_or("the ports listing does not say whose ports they are")?;
                sockets.extend(proc_table_row(line, family, uid));
            }
            Section::Owners => {
                if let Some((inode, process)) = owner_row(line) {
                    owners.insert(inode, process);
                }
            }
            Section::Lsof => {
                let uid = uid.ok_or("the ports listing does not say whose ports they are")?;
                sockets.extend(lsof.read(line, uid));
            }
        }
    }
    if !ended {
        return Err("the ports listing was cut short".to_string());
    }
    if !listed {
        return Err(
            "the Host has neither /proc/net/tcp with awk nor lsof to list ports with".to_string(),
        );
    }
    Ok(by_port(sockets, &owners))
}

fn by_port(sockets: Vec<Socket>, owners: &HashMap<u64, ListeningProcess>) -> Vec<ListeningPort> {
    let mut ports: BTreeMap<u16, ListeningPort> = BTreeMap::new();
    for socket in sockets {
        let process = socket
            .process
            .or_else(|| socket.inode.and_then(|inode| owners.get(&inode).cloned()));
        let entry = ports.entry(socket.port).or_insert_with(|| ListeningPort {
            port: socket.port,
            addresses: Vec::new(),
            process: None,
        });
        if !entry.addresses.contains(&socket.address) {
            entry.addresses.push(socket.address);
        }
        if entry.process.is_none() {
            entry.process = process;
        }
    }
    ports
        .into_values()
        .map(|mut port| {
            port.addresses.sort();
            port
        })
        .collect()
}

/// A LISTEN row of `/proc/net/tcp` or `tcp6` owned by `uid`:
/// `sl local rem st queues timer retrnsmt uid timeout inode ...`.
fn proc_table_row(line: &str, family: Family, uid: u32) -> Option<Socket> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    if fields.len() < 10 || fields[3] != "0A" || fields[7].parse::<u32>().ok()? != uid {
        return None;
    }
    let (address, port) = fields[1].split_once(':')?;
    let port = hex_u32(port).and_then(|port| u16::try_from(port).ok())?;
    let address = match family {
        Family::V4 => IpAddr::V4(proc_ipv4(address)?),
        Family::V6 => IpAddr::V6(proc_ipv6(address)?),
    };
    (port != 0).then_some(Socket {
        port,
        address,
        inode: fields[9].parse().ok(),
        process: None,
    })
}

fn hex_u32(text: &str) -> Option<u32> {
    if text.is_empty() || text.len() > 8 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(text, 16).ok()
}

/// The kernel prints each 32-bit word of an address as the number its bytes
/// make in memory, which on the little-endian machines Dure supports reverses
/// them: 127.0.0.1 is `0100007F`.
fn proc_ipv4(text: &str) -> Option<Ipv4Addr> {
    (text.len() == 8).then_some(())?;
    Some(Ipv4Addr::from(hex_u32(text)?.to_le_bytes()))
}

fn proc_ipv6(text: &str) -> Option<Ipv6Addr> {
    if text.len() != 32 || !text.is_ascii() {
        return None;
    }
    let mut bytes = [0u8; 16];
    for (word, chunk) in bytes.chunks_exact_mut(4).enumerate() {
        chunk.copy_from_slice(&hex_u32(&text[word * 8..word * 8 + 8])?.to_le_bytes());
    }
    Some(Ipv6Addr::from(bytes))
}

/// `inode pid name`, the name possibly empty or with spaces of its own.
fn owner_row(line: &str) -> Option<(u64, ListeningProcess)> {
    let mut fields = line.splitn(3, ' ');
    let inode = fields.next()?.parse().ok()?;
    let pid = fields.next()?.parse().ok()?;
    let name = process_name(fields.next().unwrap_or_default());
    Some((inode, ListeningProcess { pid, name }))
}

fn process_name(raw: &str) -> String {
    raw.chars()
        .filter(|character| !character.is_control())
        .take(MAX_PROCESS_NAME_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

/// `lsof -F pcutn`: one field per line, a process (`p`, `c`, `u`) then its
/// files (`f`, `t`, `n`).
#[derive(Default)]
struct LsofRecord {
    pid: Option<u32>,
    command: String,
    uid: Option<u32>,
    family: Option<Family>,
}

impl LsofRecord {
    /// The socket a line completes, when its process belongs to `uid`.
    fn read(&mut self, line: &str, uid: u32) -> Option<Socket> {
        let mut characters = line.chars();
        let tag = characters.next()?;
        let value = characters.as_str();
        match tag {
            'p' => {
                *self = Self {
                    pid: value.parse().ok(),
                    ..Self::default()
                };
            }
            'c' => self.command = process_name(value),
            'u' => self.uid = value.parse().ok(),
            'f' => self.family = None,
            't' => {
                self.family = match value {
                    "IPv4" => Some(Family::V4),
                    "IPv6" => Some(Family::V6),
                    _ => None,
                };
            }
            'n' if self.uid == Some(uid) => return self.socket(value),
            _ => {}
        }
        None
    }

    /// `127.0.0.1:5173`, `[::1]:8000`, or `*:3000` for every address.
    fn socket(&self, name: &str) -> Option<Socket> {
        let (host, port) = name.rsplit_once(':')?;
        let port: u16 = port.parse().ok().filter(|port| *port != 0)?;
        let address = match (host, self.family?) {
            ("*", Family::V4) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            ("*", Family::V6) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            (host, _) => host
                .strip_prefix('[')
                .and_then(|inner| inner.strip_suffix(']'))
                .unwrap_or(host)
                .parse()
                .ok()?,
        };
        Some(Socket {
            port,
            address,
            inode: None,
            process: self.pid.map(|pid| ListeningProcess {
                pid,
                name: self.command.clone(),
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROC_HEADER: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode";

    fn proc_row(local: &str, state: &str, uid: u32, inode: u64) -> String {
        format!(
            "   0: {local} 00000000:0000 {state} 00000000:00000000 00:00000000 00000000  {uid}        0 {inode} 1 0000000000000000 100 0 0 10 0"
        )
    }

    fn v4(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn linux_rows_keep_only_this_users_listening_sockets() {
        let output = [
            "@dure ports 1".to_string(),
            "@dure uid 1000".to_string(),
            "@dure tcp".to_string(),
            PROC_HEADER.to_string(),
            // python3 -m http.server on every IPv4 address.
            proc_row("00000000:1F40", "0A", 1000, 41_229),
            // Vite on loopback.
            proc_row("0100007F:1435", "0A", 1000, 41_300),
            // Another user's server, and this user's established connection.
            proc_row("00000000:0050", "0A", 0, 9),
            proc_row("0100007F:9C40", "01", 1000, 41_301),
            "@dure tcp6".to_string(),
            PROC_HEADER.to_string(),
            // The same python3 on every IPv6 address, and a loopback-only one.
            proc_row("00000000000000000000000000000000:1F40", "0A", 1000, 41_230),
            proc_row("00000000000000000000000001000000:0BB8", "0A", 1000, 41_400),
            "@dure owners".to_string(),
            "41229 812 python3".to_string(),
            "41300 900 node".to_string(),
            "41400 950 my server".to_string(),
            "@dure end".to_string(),
        ]
        .join("\n");
        let ports = parse_listening_ports(&output).unwrap();
        assert_eq!(
            ports,
            vec![
                ListeningPort {
                    port: 3000,
                    addresses: vec!["::1".parse().unwrap()],
                    process: Some(ListeningProcess {
                        pid: 950,
                        name: "my server".to_string()
                    }),
                },
                ListeningPort {
                    port: 5173,
                    addresses: vec![v4("127.0.0.1")],
                    process: Some(ListeningProcess {
                        pid: 900,
                        name: "node".to_string()
                    }),
                },
                ListeningPort {
                    port: 8000,
                    addresses: vec![v4("0.0.0.0"), "::".parse().unwrap()],
                    process: Some(ListeningProcess {
                        pid: 812,
                        name: "python3".to_string()
                    }),
                },
            ]
        );
    }

    #[test]
    fn a_row_whose_uid_does_not_match_is_dropped_even_without_the_scripts_filter() {
        let output = [
            "@dure ports 1",
            "@dure uid 1000",
            "@dure tcp",
            &proc_row("00000000:1F40", "0A", 1001, 1),
            "@dure end",
        ]
        .join("\n");
        assert_eq!(parse_listening_ports(&output).unwrap(), Vec::new());
    }

    #[test]
    fn macos_lsof_fields_are_read_per_process_and_kept_for_this_user() {
        let output = [
            "@dure ports 1",
            "@dure uid 501",
            "@dure lsof",
            "p1234",
            "cnode",
            "u501",
            "f23",
            "tIPv4",
            "n*:3000",
            "f24",
            "tIPv6",
            "n*:3000",
            "f25",
            "tIPv4",
            "n127.0.0.1:5173",
            "p5678",
            "cPython",
            "u501",
            "f3",
            "tIPv6",
            "n[::1]:8000",
            // Another user's server, should lsof print it, and a process
            // whose user it did not say.
            "p77",
            "cnginx",
            "u0",
            "f6",
            "tIPv4",
            "n*:80",
            "p78",
            "cmystery",
            "f6",
            "tIPv4",
            "n*:81",
            "@dure end",
        ]
        .join("\n");
        let ports = parse_listening_ports(&output).unwrap();
        let node = Some(ListeningProcess {
            pid: 1234,
            name: "node".to_string(),
        });
        assert_eq!(
            ports,
            vec![
                ListeningPort {
                    port: 3000,
                    addresses: vec![v4("0.0.0.0"), "::".parse().unwrap()],
                    process: node.clone(),
                },
                ListeningPort {
                    port: 5173,
                    addresses: vec![v4("127.0.0.1")],
                    process: node,
                },
                ListeningPort {
                    port: 8000,
                    addresses: vec!["::1".parse().unwrap()],
                    process: Some(ListeningProcess {
                        pid: 5678,
                        name: "Python".to_string()
                    }),
                },
            ]
        );
    }

    #[test]
    fn a_listing_without_a_source_or_its_end_is_refused() {
        let unsupported = "@dure ports 1\n@dure uid 1000\n@dure end\n";
        assert!(
            parse_listening_ports(unsupported)
                .unwrap_err()
                .contains("neither")
        );
        let cut = "@dure ports 1\n@dure uid 1000\n@dure tcp\n";
        assert!(
            parse_listening_ports(cut)
                .unwrap_err()
                .contains("cut short")
        );
        assert!(parse_listening_ports("Welcome to the Host!\n").is_err());
        let unknown = "@dure ports 1\n@dure surprise\n@dure end\n";
        assert!(parse_listening_ports(unknown).is_err());
    }

    #[test]
    fn process_names_lose_control_characters_and_length() {
        let output = [
            "@dure ports 1".to_string(),
            "@dure uid 7".to_string(),
            "@dure tcp".to_string(),
            proc_row("0100007F:0050", "0A", 7, 5),
            "@dure owners".to_string(),
            format!("5 9 a\u{1b}[31mb{}", "x".repeat(200)),
            "@dure end".to_string(),
        ]
        .join("\n");
        let name = parse_listening_ports(&output).unwrap()[0]
            .process
            .clone()
            .unwrap()
            .name;
        assert!(name.starts_with("a[31mb"));
        assert_eq!(name.chars().count(), MAX_PROCESS_NAME_CHARS);
    }

    #[test]
    fn malformed_addresses_are_skipped_not_guessed() {
        for local in [
            "0100007F",
            "+100007F:0050",
            "0100007F:",
            "zz00007F:0050",
            "0100007F:10000",
        ] {
            let output = [
                "@dure ports 1",
                "@dure uid 7",
                "@dure tcp",
                &proc_row(local, "0A", 7, 5),
                "@dure end",
            ]
            .join("\n");
            assert_eq!(
                parse_listening_ports(&output).unwrap(),
                Vec::new(),
                "{local}"
            );
        }
    }

    #[test]
    fn a_forward_dials_loopback_unless_the_port_listens_only_elsewhere() {
        let port = |addresses: &[&str]| ListeningPort {
            port: 1,
            addresses: addresses.iter().map(|text| text.parse().unwrap()).collect(),
            process: None,
        };
        let cases: [(&[&str], &str); 6] = [
            (&["0.0.0.0", "::"], "127.0.0.1"),
            (&["127.0.0.1"], "127.0.0.1"),
            (&["::"], "::1"),
            (&["::1"], "::1"),
            (&["127.0.0.2", "10.0.0.5"], "127.0.0.2"),
            (&["10.0.0.5"], "10.0.0.5"),
        ];
        for (addresses, dialled) in cases {
            assert_eq!(
                port(addresses).forward_address(),
                dialled.parse::<IpAddr>().unwrap(),
                "{addresses:?}"
            );
        }
    }

    /// The script itself, run here.
    #[cfg(unix)]
    fn listed_by_the_script() -> Vec<ListeningPort> {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let mut shell = Command::new("sh")
            .arg("-s")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        shell
            .stdin
            .take()
            .unwrap()
            .write_all(LISTING_SCRIPT.as_bytes())
            .unwrap();
        let output = shell.wait_with_output().unwrap();
        assert!(output.status.success());
        parse_listening_ports(&String::from_utf8_lossy(&output.stdout)).unwrap()
    }

    /// A port this test listens on is listed with this process, through
    /// `/proc` on Linux and `lsof` on macOS.
    #[cfg(unix)]
    #[test]
    fn the_script_lists_a_port_this_process_listens_on() {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let ports = listed_by_the_script();
        let listed = ports
            .iter()
            .find(|listed| listed.port == port)
            .unwrap_or_else(|| panic!("port {port} is not in {ports:?}"));
        assert_eq!(listed.addresses, vec![v4("127.0.0.1")]);
        assert_eq!(
            listed.process.as_ref().map(|process| process.pid),
            Some(std::process::id())
        );
    }

    /// The name of an open file is text in a listing of open files. Here
    /// two names hold a line that shows this test's listening socket as an
    /// open file of process 1: one for a listing of each process's folder,
    /// one for a listing of each link.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_name_of_an_open_file_does_not_change_which_process_holds_a_port() {
        use std::os::fd::AsRawFd;

        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let socket = std::fs::read_link(format!("/proc/self/fd/{}", listener.as_raw_fd())).unwrap();
        let socket = socket.to_str().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let names = [
            format!("a\n/proc/1/fd:\nb -> {socket}"),
            format!("c\nlrwx------ 1 u g 64 Dec 25 10:00 /proc/1/fd/0 -> {socket}"),
        ];
        let _open: Vec<std::fs::File> = names
            .iter()
            .map(|name| {
                let file = folder.path().join(name);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::File::create(file).unwrap()
            })
            .collect();

        let ports = listed_by_the_script();
        let listed = ports.iter().find(|listed| listed.port == port).unwrap();
        assert_eq!(
            listed.process.as_ref().map(|process| process.pid),
            Some(std::process::id())
        );
    }
}
