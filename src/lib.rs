#![forbid(unsafe_code)]
// SPDX-License-Identifier: GPL-3.0-or-later
//! SigmaOS-systemd-sockets: systemd .socket unit management.
//!
//! - `.socket` unit parser: [Socket] ListenStream=, ListenDatagram=,
//!   ListenFIFO=, ListenSequentialPacket=, ListenMessageQueue=,
//!   ListenNetlink=, ListenUSBFunction=, ListenSpecial=,
//!   Accept=, MaxConnections=, MaxConnectionsPerSource=,
//!   Service=, SocketMode=, DirectoryMode=, RemoveOnStop=,
//!   FreeBind=, Transparent=, Broadcast=, PassCredentials=,
//!   PassSecurity=, Timestamping=, TCPCongestion=, IPTTL=, Mark=,
//!   SmackLabel=, SELinuxContext=.
//! - Socket address parsing: filesystem paths, TCP/UDP ports
//!   (`port`, `addr:port`, `[v6]:port`), netlink families, abstract
//!   sockets (`@name`).
//! - systemctl backend: list-units --type=socket, show properties.
//!
//! Env: `SIGMAOS_SYSTEMCTL`, `SIGMAOS_SOCKET_DIRS`.

use std::io;
use std::path::PathBuf;
use std::process::Command;

fn systemctl_bin() -> String {
    std::env::var("SIGMAOS_SYSTEMCTL").unwrap_or_else(|_| "systemctl".into())
}

fn socket_dirs() -> Vec<PathBuf> {
    if let Ok(v) = std::env::var("SIGMAOS_SOCKET_DIRS") {
        return v.split(':').map(PathBuf::from).collect();
    }
    [
        "/etc/systemd/system",
        "/run/systemd/system",
        "/usr/lib/systemd/system",
        "/lib/systemd/system",
    ]
    .iter()
    .map(PathBuf::from)
    .collect()
}

/// Socket protocol/family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocketFamily {
    /// SOCK_STREAM.
    Stream,
    /// SOCK_DGRAM.
    Datagram,
    /// SOCK_SEQPACKET.
    SeqPacket,
    /// FIFO (filesystem).
    Fifo,
    /// Message queue.
    MessageQueue,
    /// Netlink.
    Netlink,
    /// USB function (gadget).
    UsbFunction,
    /// Special file.
    Special,
    /// Unknown.
    Unknown,
}

/// A parsed listen address.
#[derive(Debug, Clone)]
pub struct ListenAddr {
    /// Protocol family.
    pub family: SocketFamily,
    /// Raw address string.
    pub address: String,
    /// Parsed port if TCP/UDP.
    pub port: Option<u16>,
    /// Filesystem path if applicable.
    pub path: Option<String>,
    /// Netlink group(s) if applicable.
    pub groups: Vec<String>,
    /// Whether abstract socket (@name).
    pub abstract_socket: bool,
}

/// Parse a Listen* value into ListenAddr.
pub fn parse_listen(family: SocketFamily, value: &str) -> ListenAddr {
    let v = value.trim();
    let mut addr = ListenAddr {
        family,
        address: v.to_string(),
        port: None,
        path: None,
        groups: Vec::new(),
        abstract_socket: false,
    };
    match family {
        SocketFamily::Stream | SocketFamily::Datagram | SocketFamily::SeqPacket => {
            // could be path, port, or host:port or [v6]:port
            if v.starts_with('/') || v.starts_with('@') {
                addr.path = Some(v.to_string());
                addr.abstract_socket = v.starts_with('@');
            } else if let Ok(port) = v.parse::<u16>() {
                addr.port = Some(port);
            } else if let Some((host, port_s)) = v.rsplit_once(':') {
                // strip brackets for v6
                let port_s = port_s.trim_start_matches(']').trim_end_matches(']');
                if let Ok(p) = port_s.parse::<u16>() {
                    addr.port = Some(p);
                    addr.address = format!("{host}:{p}");
                }
            } else {
                addr.port = v.parse::<u16>().ok();
            }
        }
        SocketFamily::Netlink => {
            // "family group1 group2..." e.g. "audit 1", "route 0 1"
            let mut parts = v.split_whitespace();
            if let Some(fam) = parts.next() {
                addr.groups.push(fam.to_string());
            }
            for g in parts {
                addr.groups.push(g.to_string());
            }
        }
        _ => {
            addr.path = Some(v.to_string());
        }
    }
    addr
}

/// A parsed .socket unit.
#[derive(Debug, Clone, Default)]
pub struct SocketUnit {
    /// Unit name (stem).
    pub name: String,
    /// Description=.
    pub description: String,
    /// Listen addresses.
    pub listens: Vec<ListenAddr>,
    /// Accept= (per-connection service).
    pub accept: bool,
    /// MaxConnections=.
    pub max_connections: Option<u32>,
    /// MaxConnectionsPerSource=.
    pub max_connections_per_source: Option<u32>,
    /// Service= (service to activate).
    pub service: Option<String>,
    /// SocketMode=.
    pub socket_mode: Option<String>,
    /// DirectoryMode=.
    pub directory_mode: Option<String>,
    /// RemoveOnStop=.
    pub remove_on_stop: bool,
    /// FreeBind=.
    pub free_bind: bool,
    /// Transparent=.
    pub transparent: bool,
    /// Broadcast=.
    pub broadcast: bool,
    /// PassCredentials=.
    pub pass_credentials: bool,
    /// PassSecurity=.
    pub pass_security: bool,
    /// Timestamping=.
    pub timestamping: bool,
    /// TCPCongestion=.
    pub tcp_congestion: Option<String>,
    /// IPTTL=.
    pub ip_ttl: Option<u32>,
    /// Mark=.
    pub mark: Option<u32>,
    /// SmackLabel=.
    pub smack_label: Option<String>,
    /// SELinuxContext=.
    pub selinux_context: Option<String>,
}

impl SocketUnit {
    /// The service activated by this socket. With Accept=yes the
    /// instance template `name@.service` is used.
    pub fn activated_service(&self) -> String {
        self.service.clone().unwrap_or_else(|| {
            let stem = self.name.trim_end_matches(".socket");
            if self.accept {
                format!("{stem}@.service")
            } else {
                format!("{stem}.service")
            }
        })
    }
    /// Number of listen addresses.
    pub fn listen_count(&self) -> usize {
        self.listens.len()
    }
    /// Whether any listen is TCP/UDP port-based.
    pub fn has_port_listeners(&self) -> bool {
        self.listens.iter().any(|l| l.port.is_some())
    }
    /// Whether any listen is filesystem-based.
    pub fn has_path_listeners(&self) -> bool {
        self.listens.iter().any(|l| l.path.is_some())
    }
}

/// Parse a .socket unit file.
pub fn parse_socket_unit(name: &str, text: &str) -> SocketUnit {
    let mut s = SocketUnit {
        name: name.to_string(),
        ..Default::default()
    };
    let mut section = String::new();
    let mut pending_key = String::new();
    let mut pending_val = String::new();

    let apply = |s: &mut SocketUnit, key: &str, val: &str, section: &str| {
        if section != "Socket" && section != "Unit" {
            // Install/other sections ignored for socket config
            if section == "Install" && key == "WantedBy" {
                // could track but not needed for socket semantics
            }
            return;
        }
        match key {
            "Description" if section == "Unit" => s.description = val.to_string(),
            "ListenStream" => s.listens.push(parse_listen(SocketFamily::Stream, val)),
            "ListenDatagram" => s.listens.push(parse_listen(SocketFamily::Datagram, val)),
            "ListenFIFO" => s.listens.push(parse_listen(SocketFamily::Fifo, val)),
            "ListenSequentialPacket" => s.listens.push(parse_listen(SocketFamily::SeqPacket, val)),
            "ListenMessageQueue" => s
                .listens
                .push(parse_listen(SocketFamily::MessageQueue, val)),
            "ListenNetlink" => s.listens.push(parse_listen(SocketFamily::Netlink, val)),
            "ListenUSBFunction" => s.listens.push(parse_listen(SocketFamily::UsbFunction, val)),
            "ListenSpecial" => s.listens.push(parse_listen(SocketFamily::Special, val)),
            "Accept" => s.accept = matches!(val, "yes" | "true" | "1"),
            "MaxConnections" => s.max_connections = val.parse().ok(),
            "MaxConnectionsPerSource" => s.max_connections_per_source = val.parse().ok(),
            "Service" => s.service = Some(val.to_string()),
            "SocketMode" => s.socket_mode = Some(val.to_string()),
            "DirectoryMode" => s.directory_mode = Some(val.to_string()),
            "RemoveOnStop" => s.remove_on_stop = !matches!(val, "no" | "false" | "0"),
            "FreeBind" => s.free_bind = matches!(val, "yes" | "true" | "1"),
            "Transparent" => s.transparent = matches!(val, "yes" | "true" | "1"),
            "Broadcast" => s.broadcast = matches!(val, "yes" | "true" | "1"),
            "PassCredentials" => s.pass_credentials = matches!(val, "yes" | "true" | "1"),
            "PassSecurity" => s.pass_security = matches!(val, "yes" | "true" | "1"),
            "Timestamping" => s.timestamping = matches!(val, "yes" | "true" | "1"),
            "TCPCongestion" => s.tcp_congestion = Some(val.to_string()),
            "IPTTL" => s.ip_ttl = val.parse().ok(),
            "Mark" => s.mark = val.parse().ok(),
            "SmackLabel" => s.smack_label = Some(val.to_string()),
            "SELinuxContext" => s.selinux_context = Some(val.to_string()),
            _ => {}
        }
    };

    for raw in text.lines() {
        let line = raw.trim_end();
        let s_line = line.trim();
        if s_line.starts_with('[') {
            section = s_line.trim_matches(|c| c == '[' || c == ']').to_string();
            pending_key.clear();
            pending_val.clear();
            continue;
        }
        if s_line.starts_with('#') || s_line.starts_with(';') || s_line.is_empty() {
            continue;
        }
        // continuation
        if !pending_key.is_empty() {
            let cont = s_line.trim_end_matches('\\').trim();
            if s_line.ends_with('\\') {
                pending_val.push(' ');
                pending_val.push_str(cont);
                continue;
            } else {
                pending_val.push(' ');
                pending_val.push_str(cont);
                apply(&mut s, &pending_key, &pending_val, &section);
                pending_key.clear();
                pending_val.clear();
                continue;
            }
        }
        let Some(eq) = s_line.find('=') else { continue };
        let k = s_line[..eq].trim().to_string();
        let v = s_line[eq + 1..].trim().to_string();
        if v.ends_with('\\') && !v.ends_with("\\\\") {
            pending_key = k;
            pending_val = v.trim_end_matches('\\').trim().to_string();
        } else {
            apply(&mut s, &k, &v, &section);
        }
    }
    if !pending_key.is_empty() {
        apply(&mut s, &pending_key, &pending_val, &section);
    }
    s
}

/// Find .socket unit file by name.
pub fn find_socket_file(name: &str) -> Option<PathBuf> {
    let fname = if name.contains('.') {
        name.to_string()
    } else {
        format!("{name}.socket")
    };
    for dir in socket_dirs() {
        let p = dir.join(&fname);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

/// Load a .socket unit.
pub fn load_socket(name_or_path: &str) -> io::Result<SocketUnit> {
    let text = if PathBuf::from(name_or_path).exists() {
        std::fs::read_to_string(name_or_path)?
    } else {
        let p = find_socket_file(name_or_path).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("socket unit {name_or_path} not found"),
            )
        })?;
        std::fs::read_to_string(p)?
    };
    let stem = PathBuf::from(name_or_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(name_or_path)
        .trim_end_matches(".socket")
        .to_string();
    Ok(parse_socket_unit(&stem, &text))
}

/// All .socket unit files found.
pub fn all_sockets() -> Vec<(String, SocketUnit)> {
    let mut out = Vec::new();
    for dir in socket_dirs() {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().and_then(|s| s.to_str()) == Some("socket") {
                    let stem = p
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string();
                    if let Ok(u) = load_socket(&p.to_string_lossy()) {
                        out.push((stem, u));
                    }
                }
            }
        }
    }
    let mut seen = std::collections::BTreeSet::new();
    out.retain(|(n, _)| seen.insert(n.clone()));
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// `systemctl list-units --type=socket` rows.
pub fn list_sockets_live() -> io::Result<Vec<(String, String, String)>> {
    let out = Command::new(systemctl_bin())
        .args([
            "list-units",
            "--type=socket",
            "--all",
            "--no-pager",
            "--no-legend",
            "--plain",
        ])
        .output()?;
    if !out.status.success() {
        return Ok(Vec::new());
    }
    let mut v = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let t = line.trim().trim_start_matches('●').trim_start();
        let parts: Vec<&str> = t.split_whitespace().collect();
        if parts.len() >= 4 {
            v.push((
                parts[0].to_string(),
                parts[2].to_string(),
                parts[3..].join(" "),
            ));
        }
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_listen_stream() {
        let a = parse_listen(SocketFamily::Stream, "/run/dbus/system_bus_socket");
        assert_eq!(a.path.as_deref(), Some("/run/dbus/system_bus_socket"));
        assert!(!a.abstract_socket);
        let b = parse_listen(SocketFamily::Stream, "@myservice");
        assert!(b.abstract_socket);
        let c = parse_listen(SocketFamily::Stream, "8080");
        assert_eq!(c.port, Some(8080));
        let d = parse_listen(SocketFamily::Stream, "192.168.1.1:80");
        assert_eq!(d.port, Some(80));
        let e = parse_listen(SocketFamily::Stream, "[::1]:443");
        assert_eq!(e.port, Some(443));
    }

    #[test]
    fn parse_netlink() {
        let a = parse_listen(SocketFamily::Netlink, "route 0 1");
        assert_eq!(a.groups, vec!["route", "0", "1"]);
    }

    #[test]
    fn parse_unit() {
        let text = "[Unit]\nDescription=D-Bus\n[Socket]\nListenStream=/run/dbus/system_bus_socket\nSocketMode=0666\nRemoveOnStop=on\nService=dbus.service\n[Install]\nWantedBy=sockets.target\n";
        let s = parse_socket_unit("dbus.socket", text);
        assert_eq!(s.listens.len(), 1);
        assert_eq!(
            s.listens[0].path.as_deref(),
            Some("/run/dbus/system_bus_socket")
        );
        assert_eq!(s.socket_mode.as_deref(), Some("0666"));
        assert!(s.remove_on_stop);
        assert_eq!(s.service.as_deref(), Some("dbus.service"));
        assert_eq!(s.activated_service(), "dbus.service");
    }

    #[test]
    fn accept_and_max() {
        let text = "[Socket]\nListenStream=80\nAccept=yes\nMaxConnections=100\nMaxConnectionsPerSource=10\n";
        let s = parse_socket_unit("web.socket", text);
        assert!(s.accept);
        assert_eq!(s.max_connections, Some(100));
        assert_eq!(s.max_connections_per_source, Some(10));
        assert_eq!(s.listens[0].port, Some(80));
        assert_eq!(s.activated_service(), "web@.service");
    }

    #[test]
    fn live_units() {
        if Command::new("systemctl").arg("--version").output().is_err() {
            return;
        }
        let units = all_sockets();
        eprintln!("{} .socket files", units.len());
        let live = list_sockets_live().unwrap();
        eprintln!("{} live socket units", live.len());
        for (n, s) in units.iter().take(8) {
            eprintln!(
                "  {n}: {} listens ({} ports, {} paths) → {}",
                s.listen_count(),
                s.listens.iter().filter(|l| l.port.is_some()).count(),
                s.listens.iter().filter(|l| l.path.is_some()).count(),
                s.activated_service()
            );
        }
    }
}
