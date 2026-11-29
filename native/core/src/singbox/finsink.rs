//! Where a Block exit set to "close with FIN" sends its TCP connections: a listener on 127.0.0.1 that closes every
//! connection it gets at once, the polite way (its side shuts down first: the client sees a FIN, not a reset).
//! sing-box has no FIN way to refuse; its route rule sends the connection here instead (`override_address`).
use std::io::Read;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::OnceLock;
use std::time::Duration;

static PORT: OnceLock<Option<u16>> = OnceLock::new();

/// the sink's port, started the first time it is asked for (None: it could not listen; the exit then refuses)
pub fn port() -> Option<u16> {
    *PORT.get_or_init(|| {
        let listener = TcpListener::bind("127.0.0.1:0").ok()?;
        let port = listener.local_addr().ok()?.port();
        std::thread::Builder::new()
            .name("fin-sink".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let _ = std::thread::Builder::new().name("fin-close".into()).spawn(move || close(stream));
                }
            })
            .ok()?;
        Some(port)
    })
}

/// FIN first, then whatever the client still sends is read and dropped until it closes too (closing with unread
/// data would send a reset instead)
fn close(mut stream: TcpStream) {
    let _ = stream.shutdown(Shutdown::Write);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut buf = [0u8; 4096];
    while let Ok(n) = stream.read(&mut buf) {
        if n == 0 {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closes_with_fin() {
        let port = port().expect("the sink listens");
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut buf = [0u8; 8];
        // a clean end of stream (FIN), not a reset
        assert_eq!(s.read(&mut buf).unwrap(), 0);
    }
}
