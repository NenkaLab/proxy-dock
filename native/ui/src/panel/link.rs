//! The panel's line to the core process: one TCP connection on 127.0.0.1, one JSON object per line (as
//! app/src/ipc.rs). The core starts the panel with ROUTEDOCK_IPC="<port> <token>"; the panel says hello as a
//! panel and gets ev "hello", then "panel" / "settings" / "language" / "close_window". Reading runs on its own
//! thread; the UI drains what came.

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    sync::{
        Arc, Mutex,
        mpsc::{Receiver, channel},
    },
    thread,
};

use serde_json::{Value, json};

pub const ENV: &str = "ROUTEDOCK_IPC";
/// the longest line read (as app/src/ipc.rs `MAX_LINE`)
const MAX_LINE: u64 = 64 * 1024 * 1024;

/// What this process is to the core.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// the window: it gets the cards, the canvas, ...
    Window,
    /// the tray's status panel
    Panel,
    /// asks for the lock before a desktop shortcut's action (gets what a panel gets, and "ask", "ask_done")
    Ask,
}

pub struct Link {
    writer: Arc<Mutex<TcpStream>>,
    pub events: Receiver<Value>,
}

impl Link {
    /// Connects to the core named by ROUTEDOCK_IPC and says hello as a status panel.
    pub fn connect() -> std::io::Result<Self> {
        Self::connect_as(Role::Panel)
    }

    pub fn connect_as(role: Role) -> std::io::Result<Self> {
        let env = std::env::var(ENV).map_err(|_| std::io::Error::other("ROUTEDOCK_IPC not set"))?;
        let (port, token) = env.split_once(' ').ok_or_else(|| std::io::Error::other("bad ROUTEDOCK_IPC"))?;
        let port: u16 = port.parse().map_err(std::io::Error::other)?;
        let stream = TcpStream::connect(("127.0.0.1", port))?;
        stream.set_nodelay(true)?;
        // (a second handle for reading; std's clone is inheritable on Windows, but this process starts nothing)
        #[allow(clippy::disallowed_methods)]
        let read = stream.try_clone()?;
        let writer = Arc::new(Mutex::new(stream));
        let link = {
            let (tx, rx) = channel();
            thread::Builder::new()
                .name("ipc-read".into())
                .spawn(move || {
                    let mut r = BufReader::new(read);
                    loop {
                        let mut line = Vec::new();
                        match (&mut r).take(MAX_LINE + 1).read_until(b'\n', &mut line) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {}
                        }
                        if let Ok(v) = serde_json::from_slice::<Value>(&line)
                            && tx.send(v).is_err()
                        {
                            break;
                        }
                    }
                    // the core went away: tell the UI
                    let _ = tx.send(json!({"ev": "close_window"}));
                })
                .expect("ipc thread");
            Link { writer, events: rx }
        };
        link.send(json!({"cmd": "hello", "token": token, "panel": role != Role::Window, "ask": role == Role::Ask}));
        Ok(link)
    }

    /// A handle to send with from elsewhere (the connection stays open while the link does).
    pub fn sender(&self) -> Sender {
        Sender(self.writer.clone())
    }

    /// The events, to wait on elsewhere (this link keeps only the way to send).
    pub fn take_events(&mut self) -> Receiver<Value> {
        std::mem::replace(&mut self.events, channel().1)
    }

    pub fn send(&self, v: Value) {
        let mut line = serde_json::to_vec(&v).unwrap_or_default();
        line.push(b'\n');
        if let Ok(mut w) = self.writer.lock() {
            let _ = w.write_all(&line);
        }
    }
}

/// Sends to the core; cheap to clone.
#[derive(Clone)]
pub struct Sender(Arc<Mutex<TcpStream>>);

impl Sender {
    /// one, and what it says
    #[cfg(test)]
    pub fn heard() -> (Self, TcpStream) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let out = TcpStream::connect(l.local_addr().expect("an address")).expect("a connection");
        (Self(Arc::new(Mutex::new(out))), l.accept().expect("a connection").0)
    }

    /// one that nobody listens to
    #[cfg(test)]
    pub fn unheard() -> Self {
        let l = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        Self(Arc::new(Mutex::new(TcpStream::connect(l.local_addr().expect("an address")).expect("a connection"))))
    }

    pub fn send(&self, v: &Value) {
        let mut line = serde_json::to_vec(v).unwrap_or_default();
        line.push(b'\n');
        if let Ok(mut w) = self.0.lock() {
            let _ = w.write_all(&line);
        }
    }
}
