#![forbid(unsafe_code)]
//! SigmaOS-systemd-sockets — socket unit CLI.
//!
//! Commands:
//!   list                  all .socket units
//!   show <unit>           parsed listens + options
//!   live                  systemctl list-units --type=socket
//!   parse <file>          parse a .socket file
//!   listens <unit>        listen addresses only
//!
//! Env: SIGMAOS_SYSTEMCTL, SIGMAOS_SOCKET_DIRS.

use std::process::ExitCode;

use systemd_sockets::{all_sockets, list_sockets_live, load_socket, parse_socket_unit};

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-systemd-sockets: {msg}");
    ExitCode::from(1)
}

fn usage() -> ExitCode {
    eprintln!("usage: sigmaos-systemd-sockets <list|show|live|parse|listens> ...");
    ExitCode::from(2)
}

fn family_name(f: systemd_sockets::SocketFamily) -> &'static str {
    use systemd_sockets::SocketFamily::*;
    match f {
        Stream => "stream",
        Datagram => "datagram",
        SeqPacket => "seqpacket",
        Fifo => "fifo",
        MessageQueue => "mq",
        Netlink => "netlink",
        UsbFunction => "usb",
        Special => "special",
        Unknown => "unknown",
    }
}

fn print_unit(name: &str, s: &systemd_sockets::SocketUnit) {
    println!("{name} → {}", s.activated_service());
    for l in &s.listens {
        let detail = if let Some(p) = &l.path {
            p.clone()
        } else if let Some(p) = l.port {
            format!("port {}", p)
        } else {
            l.address.clone()
        };
        let extra = if l.abstract_socket { " (abstract)" } else { "" };
        println!("  {} {}{}", family_name(l.family), detail, extra);
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else {
        return usage();
    };
    match cmd.as_str() {
        "list" => {
            let units = all_sockets();
            if units.is_empty() {
                println!("no .socket units found");
            }
            for (n, s) in units {
                print_unit(&n, &s);
            }
            ExitCode::SUCCESS
        }
        "show" => {
            let Some(n) = args.get(1) else { return usage() };
            match load_socket(n) {
                Ok(s) => {
                    print_unit(n, &s);
                    println!("description: {}", s.description);
                    println!("accept: {}", s.accept);
                    println!("max_connections: {:?}", s.max_connections);
                    println!(
                        "max_connections_per_source: {:?}",
                        s.max_connections_per_source
                    );
                    println!("service: {:?}", s.service);
                    println!("socket_mode: {:?}", s.socket_mode);
                    println!("directory_mode: {:?}", s.directory_mode);
                    println!("remove_on_stop: {}", s.remove_on_stop);
                    println!("free_bind: {}", s.free_bind);
                    println!("transparent: {}", s.transparent);
                    println!("pass_credentials: {}", s.pass_credentials);
                    println!("pass_security: {}", s.pass_security);
                    println!("timestamping: {}", s.timestamping);
                    println!("tcp_congestion: {:?}", s.tcp_congestion);
                    println!("ip_ttl: {:?}", s.ip_ttl);
                    println!("mark: {:?}", s.mark);
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "live" => match list_sockets_live() {
            Ok(v) => {
                for (u, s, d) in v {
                    println!("{u}\t{s}\t{d}");
                }
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        "parse" => {
            let Some(f) = args.get(1) else { return usage() };
            match std::fs::read_to_string(f) {
                Ok(text) => {
                    let name = std::path::Path::new(f)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("socket");
                    let s = parse_socket_unit(name, &text);
                    print_unit(name, &s);
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "listens" => {
            let Some(n) = args.get(1) else { return usage() };
            match load_socket(n) {
                Ok(s) => {
                    for l in &s.listens {
                        println!("{}", l.address);
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        _ => usage(),
    }
}
