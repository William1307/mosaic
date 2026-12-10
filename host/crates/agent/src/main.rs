//! Mosaic host agent (Windows only).
//!
//!   mosaic-agent [--listen ADDR] [--log PATH] [--poll-ms N] [--name NAME] [--layout]
//!                [--vibepollo-config DIR]
//!   mosaic-agent --stop
//!   mosaic-agent --register-app | --unregister-app [--vibepollo-config DIR]
//!
//!   --poll-ms N  safety-net poll interval; WinEvent hooks deliver changes sooner (default 1000)
//!   --layout     move windows on the canvas so none overlap (off while the canvas is the real
//!                desktop; see ADR-0005)
//!   --vibepollo-config DIR  Vibepollo's config folder (default C:\Program Files\Apollo\config).
//!                The side channel is TLS with Vibepollo's certificate, open only to its paired
//!                clients; with APOLLO_CLIENT_UUID set (started by Vibepollo), only to that client
//!                (ADR-0008). Reading the key needs the user's admin token ("elevated": true).
//!   --stop       stop the running agent(s) and exit 0, also when none runs (Vibepollo's
//!                prep-cmd, ADR-0007: `do` and `undo` run `--stop`, `detached` starts the agent)
//!   --register-app    add (or update) the "Mosaic" app for this exe in Vibepollo's apps.json,
//!                waiting up to 30 s for Vibepollo to create it; restart ApolloService after
//!                (the installer does, ADR-0009). `--unregister-app` removes it.
//!   --log PATH   default %LOCALAPPDATA%\Mosaic\agent.log
//!
//! IMPORTANT: it must run in the logged-in user's interactive session. Started from an SSH
//! shell it lives in a different session and sees no user windows at all. Use the
//! `MosaicAgent` scheduled task (docs/windows-setup.md) or `tools/win.sh run`.

// No console window: it would show up in the window list (and on the Mac). Logs go to --log.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod win;

use std::process::ExitCode;

#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!(
        "mosaic-agent only runs on Windows. On macOS/Linux use `cargo run -p mosaic-fake-host`."
    );
    ExitCode::from(2)
}

#[cfg(windows)]
fn main() -> ExitCode {
    use mosaic_hostcore::arranger::ArrangePolicy;
    use mosaic_hostcore::source::WindowSource;
    use mosaic_hostcore::{hlog, log, spawn, tls, ServerConfig};
    use mosaic_proto::DEFAULT_PORT;
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    let mut listen = format!("0.0.0.0:{DEFAULT_PORT}");
    let mut log_path: Option<PathBuf> = None;
    let mut poll_ms: u64 = 1000;
    let mut layout = false;
    let mut app_edit: Option<bool> = None; // Some(true): --register-app, Some(false): --unregister-app
                                           // shortcut: Vibepollo's default paths; `pkey`, `cert` and `file_state` overrides in
                                           // sunshine.conf are not read. Read them if an install ever moves these files.
    let mut vibepollo = PathBuf::from(r"C:\Program Files\Apollo\config");
    let mut name = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "windows-host".into());

    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        if flag == "--stop" {
            return match win::stop_others() {
                Ok(_) => ExitCode::SUCCESS,
                Err(_) => ExitCode::FAILURE, // a non-zero exit in `do` aborts the launch: no agent could bind
            };
        }
        if flag == "--register-app" || flag == "--unregister-app" {
            app_edit = Some(flag == "--register-app");
            continue;
        }
        if flag == "--layout" {
            layout = true;
            continue;
        }
        let Some(val) = (if flag.starts_with("--") && flag != "--help" {
            it.next()
        } else {
            None
        }) else {
            eprintln!(
                "usage: mosaic-agent [--listen ADDR] [--log PATH] [--poll-ms N] [--name NAME] [--layout] [--vibepollo-config DIR] | --stop | --register-app | --unregister-app"
            );
            return ExitCode::from(2);
        };
        match flag.as_str() {
            "--listen" => listen = val,
            "--log" => log_path = Some(PathBuf::from(val)),
            "--poll-ms" => match val.parse() {
                Ok(n) if n > 0 => poll_ms = n,
                _ => {
                    eprintln!("--poll-ms must be a positive integer");
                    return ExitCode::from(2);
                }
            },
            "--name" => name = val,
            "--vibepollo-config" => vibepollo = PathBuf::from(val),
            other => {
                eprintln!("unknown argument {other}");
                return ExitCode::from(2);
            }
        }
    }

    let log_path = log_path.or_else(|| {
        let dir = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Mosaic");
        std::fs::create_dir_all(&dir).ok()?;
        Some(dir.join("agent.log"))
    });
    if let Err(e) = log::init(log_path.as_deref()) {
        eprintln!("cannot open log file: {e}");
        return ExitCode::FAILURE;
    }

    if let Some(register) = app_edit {
        use mosaic_hostcore::vibepollo_app::{register as add, unregister, update_file};
        let result = if register {
            std::env::current_exe()
                .map_err(|e| e.to_string())
                .and_then(|exe| {
                    let exe = exe.to_string_lossy().into_owned();
                    update_file(&vibepollo, Duration::from_secs(30), |s| add(s, &exe))
                })
        } else if vibepollo.join("apps.json").exists() {
            update_file(&vibepollo, Duration::ZERO, unregister)
        } else {
            Ok(()) // nothing to remove
        };
        return match result {
            Ok(()) => {
                hlog!(
                    "{} the Mosaic app in {}",
                    if register {
                        "registered"
                    } else {
                        "unregistered"
                    },
                    vibepollo.display()
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                hlog!("cannot update Vibepollo's apps: {e}");
                ExitCode::FAILURE
            }
        };
    }

    let source = win::Win32Source::new();
    let canvas = source
        .canvas()
        .expect("Win32Source always knows its canvas");
    hlog!(
        "mosaic-agent {} starting: canvas {}x{}",
        env!("CARGO_PKG_VERSION"),
        canvas.width,
        canvas.height
    );

    let session = std::env::var("APOLLO_CLIENT_UUID").ok();
    let tls = match tls::server_config_from_files(
        &vibepollo.join(r"credentials\cacert.pem"),
        &vibepollo.join(r"credentials\cakey.pem"),
        &vibepollo.join("sunshine_state.json"),
        session.clone(),
    ) {
        Ok(t) => t,
        Err(e) => {
            hlog!("cannot set up TLS: {e}. Vibepollo's key needs the user's admin token: set \"elevated\": true on the Mosaic app (ADR-0008)");
            return ExitCode::FAILURE;
        }
    };
    match &session {
        Some(uuid) => hlog!("TLS: only Vibepollo's session client {uuid}"),
        None => hlog!("TLS: any enabled Vibepollo client (no APOLLO_CLIENT_UUID)"),
    }

    let listener = match TcpListener::bind(&listen) {
        Ok(l) => l,
        Err(e) => {
            hlog!("cannot listen on {listen}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let (tx, rx) = std::sync::mpsc::channel();
    if let Err(e) = win::spawn_hooks(tx) {
        hlog!("WinEvent hooks unavailable ({e}); polling every {poll_ms} ms");
    }
    if layout {
        hlog!("layout on: windows will be moved so none overlap");
    }
    let cfg = ServerConfig {
        name,
        canvas,
        poll_interval: Duration::from_millis(poll_ms),
        changes: Some(rx),
        layout: layout.then(ArrangePolicy::default),
        tls: Some(tls),
    };
    if let Err(e) = spawn(listener, cfg, Arc::new(Mutex::new(source))) {
        hlog!("server failed to start: {e}");
        return ExitCode::FAILURE;
    }
    loop {
        std::thread::park();
    }
}
