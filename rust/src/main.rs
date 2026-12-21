//! PolyBlue — single-binary entry point.
//!
//! * `polyblue` / `polyblue daemon [--host H] [--port P]` — start the daemon
//!   (HTTP API + WebSocket + static UI on :4720 by default).
//! * `polyblue status|scan|connect|disconnect|sync|group|doctor` — CLI client
//!   that talks to a running daemon (see `polyblue --help`).

// Several struct fields intentionally mirror the TypeScript types for
// parity/documentation even when the port only reads a subset of them.
#![allow(dead_code)]

mod cli;
mod domain;
mod drivers;
mod engine;
mod json;
mod server;
mod store;

fn is_cli_command(cmd: &str) -> bool {
    matches!(
        cmd,
        "status" | "scan" | "connect" | "disconnect" | "sync" | "group" | "doctor"
    )
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let first = args.get(1).map(|s| s.as_str());
    let code = match first {
        Some("daemon") => daemon_main(&args[2..]),
        Some(cmd) if is_cli_command(cmd) => cli::run(&args[1..]),
        Some("-h") | Some("--help") | Some("help") => cli::run(&args[1..]),
        None => daemon_main(&[]),
        // Unknown verbs fall through to the CLI dispatcher, which reports
        // `Unknown command ...` and exits 1 (TS CLI parity).
        Some(_) => cli::run(&args[1..]),
    };
    std::process::exit(code);
}

fn daemon_main(args: &[String]) -> i32 {
    let mut host = std::env::var("POLYBLUE_HOST").unwrap_or_else(|_| "0.0.0.0".to_string());
    let mut port_text = std::env::var("POLYBLUE_PORT").unwrap_or_else(|_| "4720".to_string());

    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--host" {
            if let Some(v) = args.get(i + 1) {
                host = v.clone();
                i += 1;
            }
        } else if let Some(v) = arg.strip_prefix("--host=") {
            host = v.to_string();
        } else if arg == "--port" {
            if let Some(v) = args.get(i + 1) {
                port_text = v.clone();
                i += 1;
            }
        } else if let Some(v) = arg.strip_prefix("--port=") {
            port_text = v.to_string();
        }
        i += 1;
    }

    let port: i64 = match port_text.trim().parse::<i64>() {
        Ok(p) if (0..=65535).contains(&p) => p,
        _ => {
            eprintln!(
                "[polyblue] failed to start daemon: invalid port '{}'",
                port_text
            );
            return 1;
        }
    };

    let engine = engine::Engine::new_arc(None, port, None);
    if let Err(message) = engine.initialize() {
        eprintln!("[polyblue] failed to start daemon: {}", message);
        return 1;
    }
    match server::serve(engine, &host, port) {
        Ok(()) => 0,
        Err(message) => {
            eprintln!("[polyblue] failed to start daemon: {}", message);
            1
        }
    }
}
