//! The connection between the core process (proxydock.exe, which runs the cards) and the window process
//! (proxydock-ui.exe): one TCP connection on 127.0.0.1, one JSON object per line.
//!
//! The core starts the window with PROXYDOCK_IPC="<port> <token>". The window's first line is
//! {"cmd": "hello", "token": ...}; the core answers {"ev": "hello", ...} with everything to draw, then sends
//! events ("card", "stats", "log") as they happen. Commands: start / stop (id), stop_all.

use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;

pub const ENV: &str = "PROXYDOCK_IPC";

pub fn send(stream: &mut TcpStream, v: &Value) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(v)?;
    line.push(b'\n');
    stream.write_all(&line)
}

/// the longest line read (a whole canvas or the first message with its logs fits many times over); a longer one
/// ends the connection rather than filling the memory
pub const MAX_LINE: u64 = 64 * 1024 * 1024;
/// what may come before the hello is checked: its line is short
pub const HELLO_MAX_LINE: u64 = 64 * 1024;

/// the JSON objects read from a stream, until it closes or a line is longer than its limit (lines that are not
/// JSON are skipped)
pub fn messages(stream: TcpStream) -> Messages {
    Messages { reader: BufReader::new(stream), max: MAX_LINE }
}

pub struct Messages {
    reader: BufReader<TcpStream>,
    /// the longest line accepted now
    pub max: u64,
}

impl Messages {
    /// the stream being read (to change its read timeout: on Windows a clone's setting may not reach this handle)
    pub fn stream(&self) -> &TcpStream {
        self.reader.get_ref()
    }
}

impl Iterator for Messages {
    type Item = Value;

    fn next(&mut self) -> Option<Value> {
        loop {
            let mut line = Vec::new();
            let n = (&mut self.reader).take(self.max + 1).read_until(b'\n', &mut line).ok()?;
            if n == 0 || (n as u64 > self.max && line.last() != Some(&b'\n')) {
                return None;
            }
            if let Ok(v) = serde_json::from_slice(&line) {
                return Some(v);
            }
        }
    }
}

/// constant-time comparison of the token
pub fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn pair() -> (TcpStream, TcpStream) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let (b, _) = l.accept().unwrap();
        (a, b)
    }

    #[test]
    fn a_line_past_the_limit_ends_the_stream() {
        let (mut a, b) = pair();
        let mut msgs = messages(b);
        msgs.max = 64;
        send(&mut a, &serde_json::json!({"cmd": "hello"})).unwrap();
        a.write_all(b"not json\n").unwrap();
        send(&mut a, &serde_json::json!({"cmd": "x"})).unwrap();
        a.write_all(&[b'a'; 200]).unwrap();
        a.write_all(b"\n").unwrap();
        send(&mut a, &serde_json::json!({"cmd": "never read"})).unwrap();
        assert_eq!(msgs.next().unwrap()["cmd"], "hello");
        assert_eq!(msgs.next().unwrap()["cmd"], "x");
        assert!(msgs.next().is_none(), "the long line ends it");
    }

    #[test]
    fn a_cleared_timeout_lets_a_quiet_window_stay() {
        let (mut a, b) = pair();
        b.set_read_timeout(Some(std::time::Duration::from_millis(200))).unwrap();
        let msgs = messages(b);
        msgs.stream().set_read_timeout(None).unwrap();
        let mut msgs = msgs;
        let t = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(600));
            send(&mut a, &serde_json::json!({"cmd": "late"})).unwrap();
        });
        assert_eq!(msgs.next().unwrap()["cmd"], "late", "no timeout after it was cleared");
        t.join().unwrap();
    }
}
