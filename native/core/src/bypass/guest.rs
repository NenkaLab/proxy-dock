//! The host's side of pd-agent, the same whether Hyper-V or QEMU runs the VM: requests to its control port, and the
//! 127.0.0.1 port a card's sing-box uses, relayed to its data port.

use super::hvsock;
use super::{CONTROL_PORT, DATA_PORT};
use crate::i18n::tr;
use crate::sync::Locked;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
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

/// The port a VM is reached on and the account its SOCKS5 server asks for: both stay over a renew or a restart.
pub struct Relay {
    pub port: u16,
    pub user: String,
    pub pass: String,
    link: Arc<Mutex<Link>>,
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
        std::thread::spawn(move || {
            while !st.load(Ordering::SeqCst) {
                match l.accept() {
                    Ok((c, _)) => {
                        let link = li.locked().clone();
                        std::thread::spawn(move || pipe_to_vm(c, &link));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(50))
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(200)),
                }
            }
        });
        Ok(Relay { port, user, pass, link, stop })
    }

    pub fn link(&self) -> Link {
        self.link.locked().clone()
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

fn pipe_to_vm(c: TcpStream, link: &Link) {
    let _ = c.set_nonblocking(false);
    let _ = c.set_nodelay(true);
    let Ok(v) = link.connect(DATA_PORT, Duration::from_secs(5)) else { return };
    let (Ok(mut c2), Ok(mut v2)) = (crate::net::clone_stream(&c), crate::net::clone_stream(&v)) else { return };
    let t = std::thread::spawn(move || {
        let _ = std::io::copy(&mut c2, &mut v2);
        let _ = v2.shutdown(Shutdown::Write);
    });
    let (mut v, mut c) = (v, c);
    let _ = std::io::copy(&mut v, &mut c);
    let _ = c.shutdown(Shutdown::Write);
    let _ = t.join();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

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
