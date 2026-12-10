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
//!   --identity DIR  TLS identity (ADR-0008): `client.crt`/`client.key`, and `hosts.json` with
//!               the host's pinned certificate, as the Mac client keeps them (default: the Mac's,
//!               ~/Library/Application Support/Mosaic; `protocol/test-identity` for the fake host)
//!   --plain     plain TCP, for `mosaic-fake-host --plain`
//!   --rtt N     toggle focus between two windows N times; print focus_window → focus_changed
//!               round-trip median/max (an upper bound on change → client latency), then exit
//!
//! Exit code: 0 ok, 1 connection/protocol failure, 2 bad arguments, 3 host sent an error.

use mosaic_hostcore::tls;
use mosaic_proto::{
    encode_line, read_message, write_message, Decoded, Hello, Message, Role, DEFAULT_PORT,
    PROTOCOL_VERSION,
};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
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
    rtt: Option<usize>,
    identity: PathBuf,
    plain: bool,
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
        rtt: None,
        identity: PathBuf::from(std::env::var("HOME").unwrap_or_default())
            .join("Library/Application Support/Mosaic"),
        plain: false,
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
            "--identity" => a.identity = PathBuf::from(val()?),
            "--plain" => a.plain = true,
            "--rtt" => a.rtt = Some(val()?.parse().map_err(|e| format!("--rtt: {e}"))?),
            "--for" => {
                let secs: f64 = val()?.parse().map_err(|e| format!("--for: {e}"))?;
                a.run_for = Some(Duration::from_secs_f64(secs));
            }
            "-h" | "--help" => {
                println!("usage: mosaic-fake-client [--host ADDR] [--json] [--once] [--focus ID] [--close ID] [--for SECS] [--record PATH] [--rtt N] [--identity DIR | --plain]");
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if a.plain && !tls::is_loopback(&a.host) {
        return Err("--plain only for a host on this machine: it has no authentication".into());
    }
    Ok(a)
}

/// TLS settings for `host` (ADDR:PORT) from `dir`: our certificate and key, and the host's
/// certificate pinned in `hosts.json` under its name or address, or the only host there (still a
/// pin: a different machine at that address fails the handshake).
fn tls_config(
    dir: &std::path::Path,
    host: &str,
) -> Result<std::sync::Arc<rustls::ClientConfig>, String> {
    let read = |name: &str| {
        let p = dir.join(name);
        std::fs::read(&p).map_err(|e| format!("cannot read {}: {e}", p.display()))
    };
    let name = host.rsplit_once(':').map_or(host, |(h, _)| h);
    let hosts: serde_json::Value =
        serde_json::from_slice(&read("hosts.json")?).map_err(|e| format!("hosts.json: {e}"))?;
    let pin = hosts
        .as_object()
        .and_then(|all| {
            let named = all
                .iter()
                .find(|(key, h)| key.as_str() == name || h["address"].as_str() == Some(name));
            named.or(all.iter().next().filter(|_| all.len() == 1))
        })
        .and_then(|(_, h)| h["serverCertPem"].as_str())
        .ok_or(format!(
            "{} has no host {name}: pair with it first",
            dir.join("hosts.json").display()
        ))?;
    tls::client_config(&read("client.crt")?, &read("client.key")?, pin.as_bytes())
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

/// Alternate `focus_window` between two windows (starting with one that isn't focused, since
/// focusing the focused window changes nothing) and time each until its `focus_changed`.
fn measure_rtt(
    stream: &mut impl Write,
    reader: &mut impl BufRead,
    ids: &[u64],
    focus: Option<u64>,
    n: usize,
) -> Result<String, String> {
    let mut pair: Vec<u64> = ids.iter().copied().filter(|&i| Some(i) != focus).collect();
    if let Some(f) = focus.filter(|f| ids.contains(f)) {
        pair.truncate(1);
        pair.push(f);
    }
    if pair.len() < 2 || n == 0 {
        return Err("--rtt needs N > 0 and at least two windows on the host".into());
    }
    let mut samples = Vec::with_capacity(n);
    for i in 0..n {
        let target = pair[i % 2];
        let t = Instant::now();
        write_message(stream, &Message::FocusWindow { id: target }).map_err(|e| e.to_string())?;
        loop {
            if t.elapsed() > Duration::from_secs(5) {
                return Err(format!("no focus_changed for {target} within 5 s"));
            }
            match read_message(reader) {
                Ok(Some(Decoded::Message(Message::FocusChanged { id: Some(id) })))
                    if id == target =>
                {
                    break
                }
                Ok(Some(Decoded::Message(Message::Error { message }))) => return Err(message),
                Ok(Some(_)) => {}
                Ok(None) => return Err("host closed the connection".into()),
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        samples.push(t.elapsed());
        std::thread::sleep(Duration::from_millis(100));
    }
    samples.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    Ok(format!(
        "focus round trip: n={n} median={:.1}ms max={:.1}ms",
        ms(samples[n / 2]),
        ms(samples[n - 1])
    ))
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let stream = match TcpStream::connect(&args.host) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot connect to {}: {e}", args.host);
            return ExitCode::FAILURE;
        }
    };
    let started = Instant::now();
    // Poll the deadline at least every 250 ms (a socket option: the TLS halves' clones get it too).
    stream
        .set_read_timeout(Some(Duration::from_millis(250)))
        .ok();
    let halves = if args.plain {
        stream
            .try_clone()
            .map(|r| {
                (
                    Box::new(r) as Box<dyn Read>,
                    Box::new(stream) as Box<dyn Write>,
                )
            })
            .map_err(|e| e.to_string())
    } else {
        tls_config(&args.identity, &args.host).and_then(|config| {
            let (r, w) = tls::connect(stream, config).map_err(|e| format!("TLS: {e}"))?;
            Ok((Box::new(r) as Box<dyn Read>, Box::new(w) as Box<dyn Write>))
        })
    };
    let (reader, mut writer) = match halves {
        Ok(h) => h,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let hello = Message::Hello(Hello {
        protocol: PROTOCOL_VERSION,
        role: Role::Client,
        name: "fake-client".into(),
        canvas: None,
    });
    if let Err(e) = write_message(&mut writer, &hello) {
        eprintln!("error: {e}");
        return ExitCode::FAILURE;
    }
    let mut reader = BufReader::new(reader);
    let mut saw_error = false;
    let mut canvas = None;
    let mut steps = Vec::new();
    let (mut ids, mut focus) = (Vec::new(), None);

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
            Message::WindowOpened { window } => ids.push(window.id),
            Message::WindowClosed { id } => ids.retain(|i| i != id),
            Message::FocusChanged { id } => focus = *id,
            _ => {}
        }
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
            if let Some(n) = args.rtt {
                return match measure_rtt(&mut writer, &mut reader, &ids, focus, n) {
                    Ok(line) => {
                        println!("{line}");
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("error: {e}");
                        ExitCode::FAILURE
                    }
                };
            }
            for cmd in [
                args.focus.map(|id| Message::FocusWindow { id }),
                args.close.map(|id| Message::CloseWindow { id }),
            ]
            .into_iter()
            .flatten()
            {
                if let Err(e) = write_message(&mut writer, &cmd) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use mosaic_hostcore::{spawn, MemorySource, ServerConfig};
    use mosaic_proto::{Rect, Size, Window, WindowKind};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn rtt_toggles_focus_and_reports() {
        let src = Arc::new(Mutex::new(MemorySource::new()));
        for id in [1, 2] {
            let window = Window {
                id,
                pid: 1,
                process: "app.exe".into(),
                title: String::new(),
                rect: Rect {
                    x: 0,
                    y: 0,
                    width: 10,
                    height: 10,
                },
                kind: WindowKind::Normal,
                owner: None,
            };
            src.lock().unwrap().apply(&Message::WindowOpened { window });
        }
        src.lock()
            .unwrap()
            .apply(&Message::FocusChanged { id: Some(1) });
        let cfg = ServerConfig {
            name: "test".into(),
            canvas: Size {
                width: 100,
                height: 100,
            },
            poll_interval: Duration::from_millis(5),
            changes: None,
            layout: None,
            tls: None,
        };
        let addr = spawn(TcpListener::bind("127.0.0.1:0").unwrap(), cfg, src)
            .unwrap()
            .local_addr;
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_millis(250)))
            .unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let line = measure_rtt(&mut stream, &mut reader, &[1, 2], Some(1), 4).unwrap();
        assert!(line.starts_with("focus round trip: n=4 "), "{line}");
        assert!(measure_rtt(&mut stream, &mut reader, &[1], Some(1), 4).is_err());
    }
}
