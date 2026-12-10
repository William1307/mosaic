//! TCP server: one poll thread, one accept thread, two threads per client. With
//! `ServerConfig::tls`, each client first completes a TLS handshake on its own thread (ADR-0008).
//!
//! Threads instead of async on purpose: a handful of clients, low message rate, and code
//! that any agent (or human) can follow without knowing an async runtime.

use crate::arranger::{ArrangePolicy, Arranger};
use crate::display_switch::DisplaySwitch;
use crate::hlog;
use crate::source::WindowSource;
use crate::tracker::Tracker;
use mosaic_proto::{
    read_message, write_message, Decoded, Hello, Message, Role, Size, PROTOCOL_VERSION,
};
use std::io::{self, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct ServerConfig {
    /// Shown to the client in `hello` (e.g. the Windows computer name).
    pub name: String,
    /// Size of the canvas (virtual display) window rects are relative to, unless the source
    /// reports its own (`WindowSource::canvas`).
    pub canvas: Size,
    /// How often the source is polled for changes; with `changes`, only a safety net.
    pub poll_interval: Duration,
    /// Optional "something changed at this instant" signal (the agent's WinEvent hooks):
    /// the poll loop wakes on it at once instead of waiting for the next interval (ADR-0005).
    pub changes: Option<Receiver<Instant>>,
    /// Move windows on the canvas so they don't overlap, under this policy. `None`: never move.
    pub layout: Option<ArrangePolicy>,
    /// TLS with the pairing certificates (`tls::server_config`). `None`: plain TCP, for the fake
    /// host's `--plain` and tests only.
    pub tls: Option<Arc<rustls::ServerConfig>>,
}

pub struct ServerHandle {
    pub local_addr: SocketAddr,
}

pub type SharedSource = Arc<Mutex<dyn WindowSource>>;

struct Hub {
    tracker: Tracker,
    clients: Vec<Sender<Message>>,
    /// Canvas as of the last poll; sent in each new client's `hello`.
    canvas: Size,
}

/// Start serving on `listener`. Returns immediately; work happens on background threads
/// that live as long as the process.
pub fn spawn(
    listener: TcpListener,
    mut config: ServerConfig,
    source: SharedSource,
) -> io::Result<ServerHandle> {
    let local_addr = listener.local_addr()?;
    let hub = Arc::new(Mutex::new(Hub {
        tracker: Tracker::new(),
        clients: Vec::new(),
        canvas: config.canvas,
    }));

    // Prime the tracker so the first client gets a real snapshot, not an empty one.
    {
        let mut src = source.lock().unwrap();
        let snap = src.snapshot();
        let mut h = hub.lock().unwrap();
        h.canvas = src.canvas().unwrap_or(config.canvas);
        h.tracker.update(snap);
    }

    {
        let (hub, source, interval) = (hub.clone(), source.clone(), config.poll_interval);
        let (changes, default_canvas) = (config.changes.take(), config.canvas);
        let mut arranger = config.layout.map(Arranger::new);
        let mut switch = DisplaySwitch::new();
        thread::Builder::new().name("poll".into()).spawn(move || {
            let mut latency = Latency::new(Instant::now());
            loop {
                let changed_at = wait_for_change(changes.as_ref(), interval);
                let (snap, canvas) = {
                    let mut src = source.lock().unwrap();
                    let mut snap = src.snapshot();
                    let canvas = src.canvas().unwrap_or(default_canvas);
                    let now = Instant::now();
                    for w in switch.update(canvas, &snap.windows, now) {
                        match src.restore(w.id) {
                            Ok(true) => {
                                hlog!(
                                    "display switch: restoring {}, which Windows minimized",
                                    w.id
                                );
                                switch.hold(w, now);
                            }
                            Ok(false) => {}
                            Err(e) => hlog!("display switch: restore {} failed: {e}", w.id),
                        }
                    }
                    switch.fill(&mut snap.windows, now);
                    if let Some(a) = arranger.as_mut() {
                        for (id, rect) in a.plan(canvas, &snap.windows, Instant::now()) {
                            match src.move_window(id, rect) {
                                Ok(()) => hlog!("layout: moved {id} to {},{}", rect.x, rect.y),
                                Err(e) => hlog!("layout: move {id} failed: {e}"),
                            }
                        }
                    }
                    (snap, canvas)
                };
                let mut h = hub.lock().unwrap();
                if canvas != h.canvas {
                    // shortcut: the protocol can't tell connected clients the new size, so they keep
                    // their hello canvas; the Mac crops with the size it launched Apollo at instead.
                    // Add a canvas message when a client needs the live size (e.g. several displays).
                    hlog!(
                        "canvas changed: {}x{} -> {}x{} (new clients get the new size)",
                        h.canvas.width,
                        h.canvas.height,
                        canvas.width,
                        canvas.height
                    );
                    h.canvas = canvas;
                }
                let events = h.tracker.update(snap);
                for ev in &events {
                    h.clients.retain(|c| c.send(ev.clone()).is_ok());
                }
                if let (Some(t), false) = (changed_at, events.is_empty()) {
                    let now = Instant::now();
                    if let Some(line) = latency.record(now - t, now) {
                        hlog!("{line}");
                    }
                }
            }
        })?;
    }

    thread::Builder::new()
        .name("accept".into())
        .spawn(move || {
            for stream in listener.incoming() {
                let s = match stream {
                    Ok(s) => s,
                    Err(e) => {
                        hlog!("accept failed: {e}");
                        continue;
                    }
                };
                // Its own thread, so a slow handshake doesn't hold up other clients. It goes on
                // to read the client's messages.
                let (name, tls) = (config.name.clone(), config.tls.clone());
                let (hub, source) = (hub.clone(), source.clone());
                let spawned = thread::Builder::new().name("client".into()).spawn(move || {
                    if let Err(e) = handle_client(s, &name, tls, &hub, &source) {
                        hlog!("client setup failed: {e}");
                    }
                });
                if let Err(e) = spawned {
                    hlog!("cannot start a client thread: {e}");
                }
            }
        })?;

    hlog!("listening on {local_addr}");
    Ok(ServerHandle { local_addr })
}

fn handle_client(
    stream: TcpStream,
    name: &str,
    tls: Option<Arc<rustls::ServerConfig>>,
    hub: &Arc<Mutex<Hub>>,
    source: &SharedSource,
) -> io::Result<()> {
    let peer = stream.peer_addr()?;
    stream.set_nodelay(true)?;
    let closer = stream.try_clone()?;
    let (reader, mut writer): (Box<dyn Read + Send>, Box<dyn Write + Send>) = match tls {
        Some(config) => match crate::tls::accept(stream, config) {
            Ok((r, w)) => (Box::new(r), Box::new(w)),
            Err(e) => {
                hlog!("{peer}: TLS handshake failed: {e}");
                return Ok(());
            }
        },
        None => (Box::new(stream.try_clone()?), Box::new(stream)),
    };
    hlog!("client connected: {peer}");

    let (tx, rx) = mpsc::channel::<Message>();
    // Hello, snapshot and registration under one lock, so no event falls between them.
    {
        let mut h = hub.lock().unwrap();
        tx.send(Message::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            role: Role::Host,
            name: name.to_owned(),
            canvas: Some(h.canvas),
        }))
        .ok();
        for m in h.tracker.snapshot_messages() {
            tx.send(m).ok();
        }
        h.clients.push(tx.clone());
    }

    thread::Builder::new()
        .name(format!("write {peer}"))
        .spawn(move || {
            for msg in rx {
                if write_message(&mut writer, &msg).is_err() {
                    break;
                }
            }
        })?;

    let mut reader = BufReader::new(reader);
    loop {
        match read_message(&mut reader) {
            Ok(Some(Decoded::Message(msg))) => {
                if let Some(reply) = handle_command(msg, source, peer) {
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
    let _ = closer.shutdown(Shutdown::Both);
    Ok(())
}

/// Sleeps until a change is signalled or `interval` passes. Returns when the first queued change
/// happened; the rest of a burst is drained so it costs one snapshot.
fn wait_for_change(changes: Option<&Receiver<Instant>>, interval: Duration) -> Option<Instant> {
    let Some(rx) = changes else {
        thread::sleep(interval);
        return None;
    };
    match rx.recv_timeout(interval) {
        Ok(first) => {
            while rx.try_recv().is_ok() {}
            Some(first)
        }
        Err(RecvTimeoutError::Timeout) => None,
        Err(RecvTimeoutError::Disconnected) => {
            thread::sleep(interval); // signal source gone: plain polling from here on
            None
        }
    }
}

const LATENCY_REPORT_EVERY: Duration = Duration::from_secs(10);

/// Change → messages queued for clients, summarized in the log every `LATENCY_REPORT_EVERY`.
struct Latency {
    samples: Vec<Duration>,
    since: Instant,
}

impl Latency {
    fn new(now: Instant) -> Self {
        Self {
            samples: Vec::new(),
            since: now,
        }
    }

    fn record(&mut self, d: Duration, now: Instant) -> Option<String> {
        self.samples.push(d);
        if now.duration_since(self.since) < LATENCY_REPORT_EVERY {
            return None;
        }
        self.samples.sort();
        let n = self.samples.len();
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let line = format!(
            "latency change->sent: n={n} median={:.1}ms max={:.1}ms",
            ms(self.samples[n / 2]),
            ms(self.samples[n - 1])
        );
        self.samples.clear();
        self.since = now;
        Some(line)
    }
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

    fn config() -> ServerConfig {
        ServerConfig {
            name: "test-host".into(),
            canvas: Size {
                width: 1920,
                height: 1080,
            },
            poll_interval: Duration::from_millis(10),
            changes: None,
            layout: None,
            tls: None,
        }
    }

    fn start_with(src: Arc<Mutex<MemorySource>>, cfg: ServerConfig) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        spawn(listener, cfg, src).unwrap().local_addr
    }

    fn start(src: Arc<Mutex<MemorySource>>) -> SocketAddr {
        start_with(src, config())
    }

    fn skip_snapshot<R: BufRead>(r: &mut R) {
        while next(r) != Message::SnapshotComplete {}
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
    fn hello_reports_the_canvas_the_source_has_now() {
        let src = Arc::new(Mutex::new(MemorySource::new()));
        let addr = start(src.clone());
        let (_s1, mut r1) = connect(addr, PROTOCOL_VERSION);
        assert!(matches!(next(&mut r1), Message::Hello(h) if h.canvas == Some(config().canvas)));
        skip_snapshot(&mut r1);

        // Apollo's virtual display replaces the desktop: the next poll sees the new size.
        let display = Size {
            width: 3840,
            height: 2160,
        };
        {
            let mut s = src.lock().unwrap();
            s.set_canvas(display);
            s.apply(&Message::WindowOpened { window: win(1) });
        }
        assert!(matches!(next(&mut r1), Message::WindowOpened { .. })); // that poll ran

        let (_s2, mut r2) = connect(addr, PROTOCOL_VERSION);
        assert!(matches!(next(&mut r2), Message::Hello(h) if h.canvas == Some(display)));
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
    fn change_signal_wakes_the_poll_loop_before_the_interval() {
        let src = Arc::new(Mutex::new(MemorySource::new()));
        let (tx, rx) = mpsc::channel();
        let cfg = ServerConfig {
            poll_interval: Duration::from_secs(30),
            changes: Some(rx),
            ..config()
        };
        let addr = start_with(src.clone(), cfg);
        let (_s, mut r) = connect(addr, PROTOCOL_VERSION);
        skip_snapshot(&mut r);

        let t = Instant::now();
        src.lock()
            .unwrap()
            .apply(&Message::WindowOpened { window: win(7) });
        tx.send(t).unwrap();
        assert!(matches!(next(&mut r), Message::WindowOpened { window } if window.id == 7));
        assert!(
            t.elapsed() < Duration::from_secs(5),
            "waited for the poll interval"
        );
    }

    #[test]
    fn layout_separates_overlapping_windows() {
        let src = Arc::new(Mutex::new(MemorySource::new()));
        for id in [1, 2] {
            let mut w = win(id);
            (w.rect.width, w.rect.height) = (500, 500);
            src.lock()
                .unwrap()
                .apply(&Message::WindowOpened { window: w });
        }
        let cfg = ServerConfig {
            layout: Some(ArrangePolicy {
                settle: Duration::ZERO,
                ..ArrangePolicy::default()
            }),
            ..config()
        };
        let addr = start_with(src.clone(), cfg);
        let (_s, mut r) = connect(addr, PROTOCOL_VERSION);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let ws = src.lock().unwrap().snapshot().windows;
            if !crate::layout::overlaps(ws[0].rect, ws[1].rect) {
                break;
            }
            assert!(Instant::now() < deadline, "still overlapping");
            thread::sleep(Duration::from_millis(10));
        }
        // …and the client hears about it like any other move.
        skip_snapshot(&mut r);
        let moved = loop {
            if let Message::WindowUpdated { window } = next(&mut r) {
                break window;
            }
        };
        assert_ne!((moved.rect.x, moved.rect.y), (0, 0));
    }

    #[test]
    fn latency_is_summarized_not_logged_per_change() {
        let t0 = Instant::now();
        let mut l = Latency::new(t0);
        let ms = Duration::from_millis;
        assert_eq!(l.record(ms(4), t0 + ms(100)), None);
        assert_eq!(l.record(ms(9), t0 + ms(200)), None);
        let line = l.record(ms(2), t0 + LATENCY_REPORT_EVERY).unwrap();
        assert_eq!(line, "latency change->sent: n=3 median=4.0ms max=9.0ms");
        assert_eq!(l.record(ms(1), t0 + LATENCY_REPORT_EVERY + ms(1)), None);
    }

    fn tls_config() -> ServerConfig {
        use crate::tls::{paired_clients, server_config, test_identity::*};
        let allowed = Box::new(|| paired_clients(STATE, Some(CLIENT_UUID)));
        let tls = server_config(HOST_CRT.as_bytes(), HOST_KEY.as_bytes(), allowed).unwrap();
        ServerConfig {
            tls: Some(tls),
            ..config()
        }
    }

    #[test]
    fn tls_client_gets_hello_and_snapshot() {
        use crate::tls::{client_config, connect, test_identity::*};
        let src = Arc::new(Mutex::new(MemorySource::new()));
        src.lock()
            .unwrap()
            .apply(&Message::WindowOpened { window: win(1) });
        let addr = start_with(src, tls_config());
        let tcp = TcpStream::connect(addr).unwrap();
        tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let config = client_config(
            CLIENT_CRT.as_bytes(),
            CLIENT_KEY.as_bytes(),
            HOST_CRT.as_bytes(),
        )
        .unwrap();
        let (reader, mut writer) = connect(tcp, config).unwrap();
        let hello = Hello {
            protocol: PROTOCOL_VERSION,
            role: Role::Client,
            name: "test".into(),
            canvas: None,
        };
        write_message(&mut writer, &Message::Hello(hello)).unwrap();
        let mut r = BufReader::new(reader);
        assert!(matches!(next(&mut r), Message::Hello(h) if h.role == Role::Host));
        assert!(matches!(next(&mut r), Message::WindowOpened { window } if window.id == 1));
    }

    #[test]
    fn plain_client_gets_nothing_from_a_tls_server() {
        let addr = start_with(Arc::new(Mutex::new(MemorySource::new())), tls_config());
        let (_s, mut r) = connect(addr, PROTOCOL_VERSION);
        // The server sees a broken handshake and closes without sending a protocol line.
        assert!(!matches!(read_message(&mut r), Ok(Some(_))));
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
