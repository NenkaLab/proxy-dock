//! The host's side of pd-agent, the same whether Hyper-V or QEMU runs the VM: requests to its control port, and the
//! 127.0.0.1 port a card's sing-box uses, relayed to its data port.

use super::hvsock;
use super::{CONTROL_PORT, DATA_PORT};
use crate::i18n::tr;
use crate::sync::Locked;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How a VM is reached.
#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    /// Hyper-V sockets to this VM id
    HyperV(String),
    /// QEMU's forwarded ports on 127.0.0.1; pd-agent takes only connections that send the token first
    Tcp { control: u16, data: u16, token: String },
}

impl Link {
    fn connect(&self, port: u32, timeout: Duration) -> std::io::Result<TcpStream> {
        match self {
            Link::HyperV(id) => hvsock::connect_vm(id, port, timeout),
            Link::Tcp { control, data, token } => {
                let port = if port == CONTROL_PORT { *control } else { *data };
                let mut s = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), timeout)?;
                s.set_nodelay(true)?;
                s.write_all(format!("{token}\n").as_bytes())?;
                Ok(s)
            }
        }
    }
}

/// one request to pd-agent's control port
pub fn agent(link: &Link, req: &Value) -> Result<Value, String> {
    let s = link.connect(CONTROL_PORT, Duration::from_secs(3)).map_err(|e| e.to_string())?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
    (&s).write_all(format!("{req}\n").as_bytes()).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(&s).read_line(&mut line).map_err(|e| e.to_string())?;
    serde_json::from_str(&line).map_err(|e| e.to_string())
}

/// pd-agent's `net` request (nothing asked: as it is)
pub fn set_net(link: &Link, net: &Value) -> Result<(), String> {
    if net.is_object() {
        let r = agent(link, net)?;
        if r["ok"] != json!(true) {
            return Err(r["error"].as_str().unwrap_or("network").to_string());
        }
    }
    Ok(())
}

/// Wait until pd-agent has an address, a gateway and its SOCKS5 server (DHCP may take a few seconds).
pub fn wait_address(link: &Link, wait: Duration) -> Result<Value, String> {
    super::helper::progress(&tr("Getting an address..."));
    let until = Instant::now() + wait;
    loop {
        let r = agent(link, &json!({"op": "status"}))?;
        if r["status"]["ip"].is_string() && r["status"]["gateway"].is_string() && r["status"]["singbox"] == json!(true)
        {
            return Ok(r["status"].clone());
        }
        if Instant::now() > until {
            let why = r["status"]["error"].as_str().map(String::from).unwrap_or_else(|| {
                if r["status"]["link"] == json!(false) {
                    tr("the network card has no connection")
                } else {
                    tr("no address from DHCP")
                }
            });
            return Err(tr("The direct line VM got no network: {e}").replace("{e}", &why));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// give pd-agent's SOCKS5 server its account and wait until it runs again with it
pub fn set_auth(link: &Link, user: &str, pass: &str) -> Result<(), String> {
    super::helper::progress(&tr("Starting the VM's proxy..."));
    let r = agent(link, &json!({"op": "socks_auth", "user": user, "pass": pass}))?;
    if r["ok"] != json!(true) {
        return Err(r["error"].as_str().unwrap_or("socks_auth").to_string());
    }
    // (sing-box in the VM restarts with the account: wait until it runs again)
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(300));
        if agent(link, &json!({"op": "status"})).is_ok_and(|r| r["status"]["singbox"] == json!(true)) {
            break;
        }
    }
    Ok(())
}

/// One direction of a VM's speed limit, shared by all its connections: each waits for its turn, so nothing is lost
/// (the sender slows down once the buffers on the way are full).
struct Pace {
    mbps: Arc<AtomicU32>,
    /// when what was let through so far is paid for
    paid: Mutex<Instant>,
}

impl Pace {
    /// how much may go at once after a pause
    const BURST: Duration = Duration::from_millis(100);

    fn new(mbps: Arc<AtomicU32>) -> Pace {
        Pace { mbps, paid: Mutex::new(Instant::now()) }
    }

    /// how long `bytes` that came at `now` wait
    fn delay(&self, bytes: usize, now: Instant) -> Duration {
        let mbps = self.mbps.load(Ordering::Relaxed);
        if mbps == 0 {
            return Duration::ZERO;
        }
        let mut paid = self.paid.locked();
        let from = now.checked_sub(Pace::BURST).unwrap_or(now).max(*paid);
        *paid = from + Duration::from_secs_f64(bytes as f64 / (mbps as f64 * 125_000.0));
        paid.saturating_duration_since(now)
    }

    /// everything `from` sends goes to `to`, until one of them ends
    fn copy(&self, mut from: impl Read, mut to: impl Write) {
        // (small reads: with a low limit the other connections' turn comes soon)
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            let n = match from.read(&mut buf) {
                Ok(0) => return,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return,
            };
            let wait = self.delay(n, Instant::now());
            if !wait.is_zero() {
                std::thread::sleep(wait);
            }
            if to.write_all(&buf[..n]).is_err() {
                return;
            }
        }
    }
}

/// The port a VM is reached on and the account its SOCKS5 server asks for: both stay over a renew or a restart.
pub struct Relay {
    pub port: u16,
    pub user: String,
    pub pass: String,
    link: Arc<Mutex<Link>>,
    mbps: Arc<AtomicU32>,
    stop: Arc<AtomicBool>,
}

impl Relay {
    /// 127.0.0.1:<port> -> the VM's data port, one connection to the VM for each
    pub fn start(link: Link, user: String, pass: String) -> Result<Relay, String> {
        let l = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let port = l.local_addr().map_err(|e| e.to_string())?.port();
        l.set_nonblocking(true).map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let link = Arc::new(Mutex::new(link));
        let (st, li) = (stop.clone(), link.clone());
        let mbps = Arc::new(AtomicU32::new(0));
        let paces = Arc::new((Pace::new(mbps.clone()), Pace::new(mbps.clone())));
        std::thread::spawn(move || {
            while !st.load(Ordering::SeqCst) {
                match l.accept() {
                    Ok((c, _)) => {
                        let (link, paces) = (li.locked().clone(), paces.clone());
                        std::thread::spawn(move || pipe_to_vm(c, &link, &paces));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(50))
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(200)),
                }
            }
        });
        Ok(Relay { port, user, pass, link, mbps, stop })
    }

    pub fn link(&self) -> Link {
        self.link.locked().clone()
    }

    /// At most `mbps` in each direction, over all connections (0 = no limit); at once, for those open too.
    pub fn limit(&self, mbps: u32) {
        self.mbps.store(mbps, Ordering::Relaxed);
    }

    /// The VM was started anew: new connections go there.
    pub fn moved(&self, link: Link) {
        *self.link.locked() = link;
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// `paces`: to the VM, and from it
fn pipe_to_vm(c: TcpStream, link: &Link, paces: &Arc<(Pace, Pace)>) {
    let _ = c.set_nonblocking(false);
    let _ = c.set_nodelay(true);
    let Ok(v) = link.connect(DATA_PORT, Duration::from_secs(5)) else { return };
    let (Ok(mut c2), Ok(mut v2)) = (crate::net::clone_stream(&c), crate::net::clone_stream(&v)) else { return };
    let up = paces.clone();
    let t = std::thread::spawn(move || {
        up.0.copy(&mut c2, &mut v2);
        let _ = v2.shutdown(Shutdown::Write);
    });
    paces.1.copy(&v, &c);
    let _ = c.shutdown(Shutdown::Write);
    let _ = t.join();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limit_is_shared_and_leaves_no_debt_or_credit_of_a_pause() {
        let mbps = Arc::new(AtomicU32::new(8));
        let pace = Pace::new(mbps.clone());
        let t0 = Instant::now() + Duration::from_secs(10);
        let ms = |n: usize, at: u64| pace.delay(n, t0 + Duration::from_millis(at)).as_millis();
        // 8 Mbps = 1000 bytes in a millisecond; a tenth of a second at once, however long nothing went
        assert_eq!((ms(100_000, 0), ms(10_000, 0), ms(10_000, 0)), (0, 10, 20));
        assert_eq!(ms(10_000, 25), 5);
        assert_eq!(ms(150_000, 5_000), 50);
        mbps.store(0, Ordering::Relaxed);
        assert_eq!(ms(100_000_000, 5_000), 0);
    }

    #[test]
    fn a_relays_limit_holds_both_ways_for_connections_already_open() {
        const MIB: usize = 1 << 20;
        // a VM that sends a MiB, then takes one, on each connection
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let data = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut token = [0u8; 4];
            s.read_exact(&mut token).unwrap();
            loop {
                let mut got = vec![0u8; MIB];
                if s.write_all(&got).is_err() || s.read_exact(&mut got).is_err() || s.write_all(b"!").is_err() {
                    return;
                }
            }
        });
        let relay = Relay::start(Link::Tcp { control: 1, data, token: "tok".into() }, "u".into(), "p".into()).unwrap();
        relay.limit(40);
        let mut s = TcpStream::connect(("127.0.0.1", relay.port)).unwrap();
        let mut buf = vec![0u8; MIB];
        // 40 Mbps = 5 MB a second: 0.2 s for a MiB, a tenth of a second of it at once
        let least = Duration::from_millis(90);
        let t = Instant::now();
        s.read_exact(&mut buf).unwrap();
        assert!(t.elapsed() > least, "from the VM: {:?}", t.elapsed());
        let t = Instant::now();
        s.write_all(&buf).unwrap();
        s.read_exact(&mut [0u8; 1]).unwrap();
        assert!(t.elapsed() > least, "to the VM: {:?}", t.elapsed());
    }

    #[test]
    fn a_relay_shows_the_token_and_follows_its_vm() {
        let vm = |answer: &'static [u8]| {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            let t = std::thread::spawn(move || {
                let (mut s, _) = l.accept().unwrap();
                let mut got = [0u8; 8];
                s.read_exact(&mut got).unwrap();
                s.write_all(answer).unwrap();
                got
            });
            (Link::Tcp { control: 1, data: port, token: "tok".into() }, t)
        };
        let ask = |port: u16| {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.write_all(b"ping").unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).unwrap();
            out
        };
        let (first, seen) = vm(b"one");
        let relay = Relay::start(first, "u".into(), "p".into()).unwrap();
        assert_eq!((ask(relay.port), &seen.join().unwrap()), ("one".into(), b"tok\nping"));
        let (second, seen) = vm(b"two");
        relay.moved(second);
        assert_eq!((ask(relay.port), &seen.join().unwrap()), ("two".into(), b"tok\nping"));
    }
}
