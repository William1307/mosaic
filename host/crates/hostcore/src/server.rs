//! TCP server: one poll thread, one accept thread, two threads per client.
//!
//! Threads instead of async on purpose: a handful of clients, low message rate, and code
//! that any agent (or human) can follow without knowing an async runtime.

use crate::hlog;
use crate::source::WindowSource;
use crate::tracker::Tracker;
use mosaic_proto::{
    read_message, write_message, Decoded, Hello, Message, Role, Size, PROTOCOL_VERSION,
};
use std::io::{self, BufReader};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct ServerConfig {
    /// Shown to the client in `hello` (e.g. the Windows computer name).
    pub name: String,
    /// Size of the canvas (virtual display) window rects are relative to.
    pub canvas: Size,
    /// How often the source is polled for changes.
    pub poll_interval: Duration,
}

pub struct ServerHandle {
    pub local_addr: SocketAddr,
}

pub type SharedSource = Arc<Mutex<dyn WindowSource>>;

struct Hub {
    tracker: Tracker,
    clients: Vec<Sender<Message>>,
}

/// Start serving on `listener`. Returns immediately; work happens on background threads
/// that live as long as the process.
pub fn spawn(
    listener: TcpListener,
    config: ServerConfig,
    source: SharedSource,
) -> io::Result<ServerHandle> {
    let local_addr = listener.local_addr()?;
    let hub = Arc::new(Mutex::new(Hub {
        tracker: Tracker::new(),
        clients: Vec::new(),
    }));

    // Prime the tracker so the first client gets a real snapshot, not an empty one.
    {
        let snap = source.lock().unwrap().snapshot();
        hub.lock().unwrap().tracker.update(snap);
    }

    {
        let (hub, source, interval) = (hub.clone(), source.clone(), config.poll_interval);
        thread::Builder::new()
            .name("poll".into())
            .spawn(move || loop {
                thread::sleep(interval);
                let snap = source.lock().unwrap().snapshot();
                let mut h = hub.lock().unwrap();
                let events = h.tracker.update(snap);
                for ev in &events {
                    h.clients.retain(|c| c.send(ev.clone()).is_ok());
                }
            })?;
    }

    thread::Builder::new()
        .name("accept".into())
        .spawn(move || {
            for stream in listener.incoming() {
                match stream {
                    Ok(s) => {
                        if let Err(e) = handle_client(s, &config, &hub, &source) {
                            hlog!("client setup failed: {e}");
                        }
                    }
                    Err(e) => hlog!("accept failed: {e}"),
                }
            }
        })?;

    hlog!("listening on {local_addr}");
    Ok(ServerHandle { local_addr })
}

fn handle_client(
    stream: TcpStream,
    config: &ServerConfig,
    hub: &Arc<Mutex<Hub>>,
    source: &SharedSource,
) -> io::Result<()> {
    let peer = stream.peer_addr()?;
    stream.set_nodelay(true)?;
    hlog!("client connected: {peer}");

    let (tx, rx) = mpsc::channel::<Message>();
    tx.send(Message::Hello(Hello {
        protocol: PROTOCOL_VERSION,
        role: Role::Host,
        name: config.name.clone(),
        canvas: Some(config.canvas),
    }))
    .ok();
    // Snapshot and registration under one lock, so no event falls between them.
    {
        let mut h = hub.lock().unwrap();
        for m in h.tracker.snapshot_messages() {
            tx.send(m).ok();
        }
        h.clients.push(tx.clone());
    }

    let mut writer = stream.try_clone()?;
    thread::Builder::new()
        .name(format!("write {peer}"))
        .spawn(move || {
            for msg in rx {
                if write_message(&mut writer, &msg).is_err() {
                    break;
                }
            }
        })?;

    let source = source.clone();
    thread::Builder::new()
        .name(format!("read {peer}"))
        .spawn(move || {
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            loop {
                match read_message(&mut reader) {
                    Ok(Some(Decoded::Message(msg))) => {
                        if let Some(reply) = handle_command(msg, &source, peer) {
                            let fatal = reply_is_fatal(&reply);
                            tx.send(reply).ok();
                            if fatal {
                                break;
                            }
                        }
                    }
                    Ok(Some(Decoded::Unknown(ty))) => {
                        hlog!("{peer}: ignoring unknown message type {ty:?}")
                    }
                    Ok(None) => break,
                    Err(e) => {
                        hlog!("{peer}: read error: {e}");
                        break;
                    }
                }
            }
            hlog!("client disconnected: {peer}");
            // Give the writer a moment to flush a final error, then close both halves.
            thread::sleep(Duration::from_millis(50));
            let _ = stream.shutdown(Shutdown::Both);
        })?;
    Ok(())
}

const VERSION_MISMATCH: &str = "protocol version mismatch";

fn reply_is_fatal(reply: &Message) -> bool {
    matches!(reply, Message::Error { message } if message.starts_with(VERSION_MISMATCH))
}

/// Failed commands are logged here (the agent has no console) and returned to the client.
fn command_error(peer: SocketAddr, what: &str, res: Result<(), String>) -> Option<Message> {
    let message = res.err()?;
    hlog!("{peer}: {what} failed: {message}");
    Some(Message::Error { message })
}

/// Returns a message to send back to this client, if any.
fn handle_command(msg: Message, source: &SharedSource, peer: SocketAddr) -> Option<Message> {
    match msg {
        Message::Hello(h) => {
            hlog!(
                "{peer}: hello from {:?} ({:?}, protocol {})",
                h.name,
                h.role,
                h.protocol
            );
            (h.protocol != PROTOCOL_VERSION).then(|| Message::Error {
                message: format!(
                    "{VERSION_MISMATCH}: host speaks {PROTOCOL_VERSION}, client sent {}",
                    h.protocol
                ),
            })
        }
        Message::FocusWindow { id } => {
            command_error(peer, "focus", source.lock().unwrap().focus(id))
        }
        Message::CloseWindow { id } => {
            command_error(peer, "close", source.lock().unwrap().close(id))
        }
        Message::Error { message } => {
            hlog!("{peer}: client reported error: {message}");
            None
        }
        other => {
            hlog!(
                "{peer}: ignoring host-only message {:?} sent by client",
                other.type_name()
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::MemorySource;
    use mosaic_proto::{Rect, Window, WindowKind};
    use std::io::BufRead;
    use std::time::Instant;

    fn win(id: u64) -> Window {
        Window {
            id,
            pid: 1,
            process: "app.exe".into(),
            title: format!("w{id}"),
            rect: Rect {
                x: 0,
                y: 0,
                width: 10,
                height: 10,
            },
            kind: WindowKind::Normal,
            owner: None,
        }
    }

    fn start(src: Arc<Mutex<MemorySource>>) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let cfg = ServerConfig {
            name: "test-host".into(),
            canvas: Size {
                width: 1920,
                height: 1080,
            },
            poll_interval: Duration::from_millis(10),
        };
        spawn(listener, cfg, src).unwrap().local_addr
    }

    fn next<R: BufRead>(r: &mut R) -> Message {
        match read_message(r).unwrap().expect("unexpected EOF") {
            Decoded::Message(m) => m,
            Decoded::Unknown(t) => panic!("unknown {t}"),
        }
    }

    fn connect(addr: SocketAddr, protocol: u32) -> (TcpStream, BufReader<TcpStream>) {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write_message(
            &mut s,
            &Message::Hello(Hello {
                protocol,
                role: Role::Client,
                name: "test".into(),
                canvas: None,
            }),
        )
        .unwrap();
        let r = BufReader::new(s.try_clone().unwrap());
        (s, r)
    }

    #[test]
    fn handshake_snapshot_live_updates_and_focus_command() {
        let src = Arc::new(Mutex::new(MemorySource::new()));
        src.lock()
            .unwrap()
            .apply(&Message::WindowOpened { window: win(1) });
        let addr = start(src.clone());
        let (mut s, mut r) = connect(addr, PROTOCOL_VERSION);

        assert!(
            matches!(next(&mut r), Message::Hello(h) if h.role == Role::Host && h.canvas.is_some())
        );
        assert!(matches!(next(&mut r), Message::WindowOpened { window } if window.id == 1));
        assert_eq!(next(&mut r), Message::FocusChanged { id: None });
        assert_eq!(next(&mut r), Message::SnapshotComplete);

        src.lock()
            .unwrap()
            .apply(&Message::WindowOpened { window: win(2) });
        assert!(matches!(next(&mut r), Message::WindowOpened { window } if window.id == 2));

        write_message(&mut s, &Message::FocusWindow { id: 2 }).unwrap();
        assert_eq!(next(&mut r), Message::FocusChanged { id: Some(2) });

        write_message(&mut s, &Message::CloseWindow { id: 2 }).unwrap();
        assert_eq!(next(&mut r), Message::WindowClosed { id: 2 });
        assert_eq!(next(&mut r), Message::FocusChanged { id: None });
    }

    #[test]
    fn command_on_unknown_window_returns_error() {
        let addr = start(Arc::new(Mutex::new(MemorySource::new())));
        let (mut s, mut r) = connect(addr, PROTOCOL_VERSION);
        let deadline = Instant::now() + Duration::from_secs(5);
        while next(&mut r) != Message::SnapshotComplete {
            assert!(Instant::now() < deadline);
        }
        write_message(&mut s, &Message::FocusWindow { id: 42 }).unwrap();
        assert!(matches!(next(&mut r), Message::Error { message } if message.contains("42")));
    }

    #[test]
    fn wrong_protocol_version_gets_error_then_disconnect() {
        let addr = start(Arc::new(Mutex::new(MemorySource::new())));
        let (_s, mut r) = connect(addr, 999);
        loop {
            match read_message(&mut r) {
                Ok(Some(Decoded::Message(Message::Error { message }))) => {
                    assert!(message.starts_with(VERSION_MISMATCH));
                    break;
                }
                Ok(Some(_)) => continue,
                other => panic!("expected an error message, got {other:?}"),
            }
        }
        // Then the host closes the connection.
        loop {
            match read_message(&mut r) {
                Ok(None) | Err(_) => break,
                Ok(Some(_)) => continue,
            }
        }
    }
}
