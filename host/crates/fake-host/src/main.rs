//! Fake host: replays a scenario file through the *real* host server and tracker,
//! so the Mac client can be developed and tested with no Windows machine.
//!
//!   cargo run -p mosaic-fake-host -- [--scenario PATH] [--listen ADDR] [--speed X] [--once]
//!                                    [--identity DIR | --plain]
//!
//! TLS like the agent (ADR-0008), with `host.crt`/`host.key` and the paired clients of
//! `sunshine_state.json` in DIR (default `protocol/test-identity`). `--plain`: plain TCP, loopback only.
//!
//! Scenarios live in `protocol/scenarios/`. Each step is a host→client message applied
//! to an in-memory window state at `at_ms`; the server then derives events from that state,
//! exactly as it does for real windows.

use mosaic_hostcore::{hlog, log, spawn, tls, MemorySource, ServerConfig};
use mosaic_proto::{Message, Size, DEFAULT_PORT};
use serde::Deserialize;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Deserialize)]
struct Scenario {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default, rename = "loop")]
    looping: bool,
    canvas: Size,
    steps: Vec<Step>,
}

#[derive(Debug, Deserialize)]
struct Step {
    at_ms: u64,
    message: Message,
}

struct Args {
    scenario: PathBuf,
    listen: String,
    speed: f64,
    once: bool,
    identity: PathBuf,
    plain: bool,
}

fn default_scenario() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../protocol/scenarios/basic.json")
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        scenario: default_scenario(),
        listen: format!("127.0.0.1:{DEFAULT_PORT}"),
        speed: 1.0,
        once: false,
        identity: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../protocol/test-identity"),
        plain: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut val = || it.next().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--scenario" => a.scenario = PathBuf::from(val()?),
            "--listen" => a.listen = val()?,
            "--speed" => a.speed = val()?.parse().map_err(|e| format!("--speed: {e}"))?,
            "--once" => a.once = true,
            "--identity" => a.identity = PathBuf::from(val()?),
            "--plain" => a.plain = true,
            "-h" | "--help" => {
                println!("usage: mosaic-fake-host [--scenario PATH] [--listen ADDR] [--speed X] [--once] [--identity DIR | --plain]");
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    if a.plain && !tls::is_loopback(&a.listen) {
        return Err(
            "--plain only on loopback (--listen 127.0.0.1:PORT): it has no authentication".into(),
        );
    }
    if a.speed <= 0.0 {
        return Err("--speed must be > 0".into());
    }
    Ok(a)
}

fn load(path: &PathBuf) -> Result<Scenario, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let s: Scenario =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    for (i, step) in s.steps.iter().enumerate() {
        let ok = matches!(
            step.message,
            Message::WindowOpened { .. }
                | Message::WindowUpdated { .. }
                | Message::WindowClosed { .. }
                | Message::FocusChanged { .. }
        );
        if !ok {
            return Err(format!(
                "step {i}: {} is not a scenario message",
                step.message.type_name()
            ));
        }
        if i > 0 && step.at_ms < s.steps[i - 1].at_ms {
            return Err(format!("step {i}: at_ms goes backwards"));
        }
    }
    Ok(s)
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    log::init(None).ok();
    let scenario = match load(&args.scenario) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    hlog!(
        "scenario {:?}: {} ({} steps)",
        scenario.name,
        scenario.description,
        scenario.steps.len()
    );

    let source = Arc::new(Mutex::new(MemorySource::new()));
    let listener = match TcpListener::bind(&args.listen) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("error: cannot listen on {}: {e}", args.listen);
            return ExitCode::FAILURE;
        }
    };
    let tls = if args.plain {
        None
    } else {
        let d = &args.identity;
        let files = (
            d.join("host.crt"),
            d.join("host.key"),
            d.join("sunshine_state.json"),
        );
        match tls::server_config_from_files(&files.0, &files.1, &files.2, None) {
            Ok(t) => Some(t),
            Err(e) => {
                eprintln!("error: {e} (or pass --plain)");
                return ExitCode::FAILURE;
            }
        }
    };
    let cfg = ServerConfig {
        name: format!("fake-host ({})", scenario.name),
        canvas: scenario.canvas,
        poll_interval: Duration::from_millis(20),
        changes: None,
        layout: None,
        tls,
    };
    if let Err(e) = spawn(listener, cfg, source.clone()) {
        eprintln!("error: {e}");
        return ExitCode::FAILURE;
    }

    loop {
        let start = Instant::now();
        for step in &scenario.steps {
            let due = start + Duration::from_secs_f64(step.at_ms as f64 / 1000.0 / args.speed);
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                thread::sleep(wait);
            }
            source.lock().unwrap().apply(&step.message);
        }
        if args.once || !scenario.looping {
            hlog!("scenario finished; still serving final state (Ctrl-C to stop)");
            loop {
                thread::park();
            }
        }
        thread::sleep(Duration::from_secs_f64(2.0 / args.speed));
        hlog!("looping scenario");
        source.lock().unwrap().reset();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_scenario_loads() {
        let dir = super::default_scenario().with_file_name("");
        let mut n = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "json") {
                super::load(&path).unwrap();
                n += 1;
            }
        }
        assert!(n > 0, "no scenarios in {}", dir.display());
    }
}
