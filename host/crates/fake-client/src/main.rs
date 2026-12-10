//! Fake client: connects to a host (the real agent or the fake host), prints what it receives,
//! and can send commands. This is how agents test the host side without the Mac app.
//!
//!   cargo run -p mosaic-fake-client -- [--host ADDR] [--json] [--once]
//!                                      [--focus ID] [--close ID] [--for SECS]
//!
//!   --once      exit after the initial snapshot (prints the host's current windows)
//!   --json      print raw protocol lines instead of the human summary
//!   --focus ID  after the snapshot, ask the host to focus window ID
//!   --close ID  after the snapshot, ask the host to close window ID
//!   --for SECS  exit after SECS seconds (default: run until the host disconnects)
//!   --record PATH  on exit, write what the host sent as a scenario for mosaic-fake-host
//!
//! Exit code: 0 ok, 1 connection/protocol failure, 2 bad arguments, 3 host sent an error.

use mosaic_proto::{
    encode_line, read_message, write_message, Decoded, Hello, Message, Role, DEFAULT_PORT,
    PROTOCOL_VERSION,
};
use std::io::BufReader;
use std::net::TcpStream;
use std::process::ExitCode;
use std::time::{Duration, Instant};

struct Args {
    host: String,
    json: bool,
    once: bool,
    focus: Option<u64>,
    close: Option<u64>,
    run_for: Option<Duration>,
    record: Option<String>,
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        host: format!("127.0.0.1:{DEFAULT_PORT}"),
        json: false,
        once: false,
        focus: None,
        close: None,
        run_for: None,
        record: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut val = || it.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--host" => {
                let h = val()?;
                a.host = if h.contains(':') {
                    h
                } else {
                    format!("{h}:{DEFAULT_PORT}")
                };
            }
            "--json" => a.json = true,
            "--once" => a.once = true,
            "--focus" => a.focus = Some(val()?.parse().map_err(|e| format!("--focus: {e}"))?),
            "--close" => a.close = Some(val()?.parse().map_err(|e| format!("--close: {e}"))?),
            "--record" => a.record = Some(val()?),
            "--for" => {
                let secs: f64 = val()?.parse().map_err(|e| format!("--for: {e}"))?;
                a.run_for = Some(Duration::from_secs_f64(secs));
            }
            "-h" | "--help" => {
                println!("usage: mosaic-fake-client [--host ADDR] [--json] [--once] [--focus ID] [--close ID] [--for SECS] [--record PATH]");
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    Ok(a)
}

fn summary(msg: &Message) -> String {
    match msg {
        Message::Hello(h) => {
            let canvas = h
                .canvas
                .map(|c| format!(" canvas {}x{}", c.width, c.height))
                .unwrap_or_default();
            format!(
                "HELLO   {:?} {:?} protocol {}{canvas}",
                h.name, h.role, h.protocol
            )
        }
        Message::WindowOpened { window: w } | Message::WindowUpdated { window: w } => {
            let tag = if matches!(msg, Message::WindowOpened { .. }) {
                "OPEN  "
            } else {
                "UPDATE"
            };
            let owner = w.owner.map(|o| format!(" owner={o}")).unwrap_or_default();
            format!(
                "{tag}  {} {} {:?} {}x{}@{},{} {:?}{owner}",
                w.id, w.process, w.title, w.rect.width, w.rect.height, w.rect.x, w.rect.y, w.kind
            )
        }
        Message::WindowClosed { id } => format!("CLOSE   {id}"),
        Message::FocusChanged { id } => format!(
            "FOCUS   {}",
            id.map(|i| i.to_string()).unwrap_or("-".into())
        ),
        Message::SnapshotComplete => "SNAPSHOT COMPLETE".into(),
        Message::Error { message } => format!("ERROR   {message}"),
        other => format!("(unexpected from host) {}", other.type_name()),
    }
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let mut stream = match TcpStream::connect(&args.host) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot connect to {}: {e}", args.host);
            return ExitCode::FAILURE;
        }
    };
    let started = Instant::now();
    // Poll the deadline at least every 250 ms.
    stream
        .set_read_timeout(Some(Duration::from_millis(250)))
        .ok();
    let hello = Message::Hello(Hello {
        protocol: PROTOCOL_VERSION,
        role: Role::Client,
        name: "fake-client".into(),
        canvas: None,
    });
    if let Err(e) = write_message(&mut stream, &hello) {
        eprintln!("error: {e}");
        return ExitCode::FAILURE;
    }
    let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
    let mut saw_error = false;
    let mut canvas = None;
    let mut steps = Vec::new();

    loop {
        if args.run_for.is_some_and(|d| started.elapsed() >= d) {
            break;
        }
        let msg = match read_message(&mut reader) {
            Ok(Some(Decoded::Message(m))) => m,
            Ok(Some(Decoded::Unknown(t))) => {
                eprintln!("(ignoring unknown message type {t:?})");
                continue;
            }
            Ok(None) => {
                eprintln!("host closed the connection");
                break;
            }
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue
            }
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        };
        if args.json {
            print!("{}", encode_line(&msg));
        } else {
            println!("{}", summary(&msg));
        }
        saw_error |= matches!(msg, Message::Error { .. });
        match &msg {
            Message::Hello(h) => canvas = h.canvas,
            Message::WindowOpened { .. }
            | Message::WindowUpdated { .. }
            | Message::WindowClosed { .. }
            | Message::FocusChanged { .. } => steps.push(serde_json::json!({
                "at_ms": started.elapsed().as_millis() as u64,
                "message": msg,
            })),
            _ => {}
        }

        if msg == Message::SnapshotComplete {
            for cmd in [
                args.focus.map(|id| Message::FocusWindow { id }),
                args.close.map(|id| Message::CloseWindow { id }),
            ]
            .into_iter()
            .flatten()
            {
                if let Err(e) = write_message(&mut stream, &cmd) {
                    eprintln!("error sending {}: {e}", cmd.type_name());
                    return ExitCode::FAILURE;
                }
            }
            if args.once {
                break;
            }
        }
    }
    if let Some(path) = &args.record {
        let name = std::path::Path::new(path)
            .file_stem()
            .map_or("recorded".into(), |s| s.to_string_lossy().into_owned());
        let scenario = serde_json::json!({
            "name": name,
            "description": "Recorded by mosaic-fake-client --record",
            "loop": false,
            "canvas": canvas,
            "steps": steps,
        });
        let text = serde_json::to_string_pretty(&scenario).expect("scenario serializes");
        if let Err(e) = std::fs::write(path, text + "\n") {
            eprintln!("error: cannot write {path}: {e}");
            return ExitCode::FAILURE;
        }
        eprintln!("recorded {} steps to {path}", steps.len());
    }
    if saw_error {
        ExitCode::from(3)
    } else {
        ExitCode::SUCCESS
    }
}
