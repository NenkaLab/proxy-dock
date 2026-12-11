//! The web dashboard: a page for a phone's browser on the same network (or this PC) that shows the cards, IF
//! switches and hand-picked groups and changes them. It lives under a secret path like the subscription for other
//! devices (`http://<LAN IP>:<port>/<secret>/`); whoever has the address can use it.
//!
//! The page reads `<secret>/state` (JSON the app refreshes every second) and posts `<secret>/do` with
//! `{"args": [...]}`, the words `proxydock-ctl` takes; only the commands in `ALLOWED` are passed on.

use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// the ctl commands the page may send
pub const ALLOWED: [&str; 8] = ["start", "stop", "restart", "switch", "group", "on", "off", "profile"];

/// what the page asked for: `proxydock-ctl` words
pub type Act = Box<dyn Fn(Vec<String>) + Send + Sync>;

#[derive(Default)]
pub struct Shared {
    pub secret: String,
    /// the state the page shows (JSON)
    pub state: String,
    /// the page's language: its texts, by key
    pub texts: Value,
}

/// A running dashboard; stops when dropped
pub struct Server {
    /// the address it listens on (0.0.0.0: every network)
    pub ip: std::net::IpAddr,
    pub port: u16,
    pub shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    pub fn start(ip: std::net::IpAddr, port: u16, act: Act) -> std::io::Result<Server> {
        let listener = TcpListener::bind(SocketAddr::new(ip, port))?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Mutex::new(Shared::default()));
        let act = Arc::new(act);
        let (flag, sh) = (stop.clone(), shared.clone());
        let thread = std::thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((s, _)) => {
                        let (sh, act) = (sh.clone(), act.clone());
                        std::thread::spawn(move || answer(s, &sh, &act));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(100)),
                }
            }
        });
        Ok(Server { ip, port, shared, stop, thread: Some(thread) })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// a request: method, path (no query), body
fn read_request(s: &mut TcpStream) -> Option<(String, String, Vec<u8>)> {
    let mut req = vec![];
    let mut buf = [0u8; 2048];
    let head_end = loop {
        if let Some(i) = req.windows(4).position(|w| w == b"\r\n\r\n") {
            break i + 4;
        }
        if req.len() > 16 * 1024 {
            return None;
        }
        match s.read(&mut buf) {
            Ok(0) | Err(_) => return None,
            Ok(n) => req.extend_from_slice(&buf[..n]),
        }
    };
    let head = String::from_utf8_lossy(&req[..head_end]).into_owned();
    let mut first = head.lines().next()?.split_whitespace();
    let method = first.next()?.to_string();
    let path = first.next()?.split('?').next()?.to_string();
    let len: usize = head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse().ok())?
        })
        .unwrap_or(0)
        .min(64 * 1024);
    let mut body = req[head_end..].to_vec();
    while body.len() < len {
        match s.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => body.extend_from_slice(&buf[..n]),
        }
    }
    body.truncate(len);
    Some((method, path, body))
}

fn answer(mut s: TcpStream, shared: &Mutex<Shared>, act: &Act) {
    let _ = s.set_nonblocking(false);
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let Some((method, path, body)) = read_request(&mut s) else { return };
    let (secret, state, texts) = {
        let sh = shared.lock().unwrap_or_else(|e| e.into_inner());
        (sh.secret.clone(), sh.state.clone(), sh.texts.clone())
    };
    let base = format!("/{secret}");
    let reply = |code: &str, ty: &str, body: &str| {
        format!(
            "HTTP/1.1 {code}\r\nContent-Type: {ty}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    };
    let out = if secret.len() < 8 {
        reply("404 Not Found", "text/plain", "")
    } else if method == "GET" && path == base {
        // (relative links need the trailing slash)
        format!("HTTP/1.1 302 Found\r\nLocation: {base}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
    } else if method == "GET" && path == format!("{base}/") {
        let page = PAGE.replace("/*TEXTS*/{}", &texts.to_string());
        reply("200 OK", "text/html; charset=utf-8", &page)
    } else if method == "GET" && path == format!("{base}/state") {
        reply("200 OK", "application/json; charset=utf-8", if state.is_empty() { "{}" } else { &state })
    } else if method == "POST" && path == format!("{base}/do") {
        let args: Vec<String> = serde_json::from_slice::<Value>(&body)
            .ok()
            .and_then(|v| v["args"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|a| a.as_str().map(String::from))
            .collect();
        if args.first().is_some_and(|a| ALLOWED.contains(&a.as_str())) && args.len() <= 3 {
            act(args);
            reply("202 Accepted", "application/json; charset=utf-8", "{}")
        } else {
            reply("400 Bad Request", "application/json; charset=utf-8", "{}")
        }
    } else {
        reply("404 Not Found", "text/plain", "")
    };
    let _ = s.write_all(out.as_bytes());
}

/// the dashboard's texts, by key, in the app's language
pub fn texts() -> Value {
    use crate::i18n::tr;
    json!({
        "title": "ProxyDock",
        "on": tr("ProxyDock on"), "off": tr("ProxyDock off"),
        "cards": tr("Proxies"), "switches": tr("Switches"), "groups": tr("Groups"), "profiles": tr("Profiles"),
        "start": tr("Start"), "stop": tr("Stop"),
        "running": tr("Running"), "stopped": tr("Stopped"), "starting": tr("Starting"), "failed": tr("Failed"),
        "offline": tr("ProxyDock does not answer"),
    })
}

const PAGE: &str = r##"<!DOCTYPE html>
<html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="robots" content="noindex"><title>ProxyDock</title>
<style>
:root{--bg:#f8f9ff;--card:#ffffff;--fg:#191c20;--dim:#43474e;--line:#c3c7cf;--pri:#0061a4;--on-pri:#fff;--ok:#1b7f3b;--bad:#ba1a1a}
@media (prefers-color-scheme:dark){:root{--bg:#111418;--card:#1d2024;--fg:#e1e2e8;--dim:#c3c7cf;--line:#43474e;--pri:#9ecaff;--on-pri:#003258;--ok:#7dd89a;--bad:#ffb4ab}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:15px/1.4 system-ui,-apple-system,"Segoe UI",sans-serif}
main{max-width:560px;margin:0 auto;padding:16px}
h1{font-size:22px;margin:4px 0 16px;display:flex;align-items:center;gap:12px}
h2{font-size:13px;color:var(--pri);margin:20px 4px 8px;font-weight:600}
.list{background:var(--card);border-radius:20px;overflow:hidden}
.row{display:flex;align-items:center;gap:12px;padding:12px 16px;border-top:1px solid var(--line)}
.row:first-child{border-top:0}.grow{flex:1;min-width:0}.name{font-weight:600;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.sub{font-size:12px;color:var(--dim)}.run{color:var(--ok)}.fail{color:var(--bad)}
button{font:inherit;font-weight:600;border:0;border-radius:20px;padding:8px 16px;background:var(--pri);color:var(--on-pri);min-height:40px}
button.tonal{background:transparent;color:var(--pri);border:1px solid var(--line)}
select{font:inherit;padding:8px;border-radius:12px;border:1px solid var(--line);background:var(--card);color:var(--fg);max-width:55%}
.sw{appearance:none;width:52px;height:32px;border-radius:16px;background:var(--line);position:relative;margin:0;flex:none;cursor:pointer}
.sw:after{content:"";position:absolute;top:4px;left:4px;width:24px;height:24px;border-radius:12px;background:var(--card);transition:left .15s}
.sw:checked{background:var(--pri)}.sw:checked:after{left:24px}
#err{display:none;color:var(--bad);margin:8px 4px}
</style></head><body><main>
<h1><span class="grow" id="title">ProxyDock</span><input type="checkbox" class="sw" id="app" aria-label="ProxyDock"></h1>
<div id="err"></div><div id="body"></div>
</main><script>
const T=/*TEXTS*/{};
const $=s=>document.querySelector(s);
const esc=s=>String(s).replace(/[&<>"']/g,c=>({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;","'":"&#39;"}[c]));
let busy=false;
async function act(args){busy=true;try{await fetch("do",{method:"POST",headers:{"Content-Type":"application/json; charset=utf-8"},body:JSON.stringify({args})})}catch(e){}busy=false;setTimeout(load,400)}
function section(title,rows){return rows.length?`<h2>${esc(title)}</h2><div class="list">${rows.join("")}</div>`:""}
function render(s){
  $("#app").checked=!!s.app_on;$("#title").textContent=s.app_on?T.on:T.off;
  const cards=(s.cards||[]).map(c=>{const st=c.state||"stopped";const cls=st=="running"?"run":st=="failed"?"fail":"";
    return `<div class="row"><div class="grow"><div class="name">${esc(c.name)}</div><div class="sub ${cls}">${esc(T[st]||st)}${c.rate?" · "+esc(c.rate):""}</div></div>`+
    `<button class="${st=="running"?"tonal":""}" data-a='${esc(JSON.stringify([st=="running"?"stop":"start",c.id]))}'>${esc(st=="running"?T.stop:T.start)}</button></div>`});
  const sws=(s.switches||[]).map(w=>`<div class="row"><div class="grow name">${esc(w.name)}</div><input type="checkbox" class="sw" ${w.on?"checked":""} aria-label="${esc(w.name)}" data-a='${esc(JSON.stringify(["switch",w.id,w.on?"off":"on"]))}'></div>`);
  const gs=(s.groups||[]).map(g=>`<div class="row"><div class="grow name">${esc(g.name)}</div><select aria-label="${esc(g.name)}" data-g="${esc(g.id)}">`+
    g.members.map(m=>`<option value="${esc(m.id)}" ${m.id==g.selected?"selected":""}>${esc(m.name)}</option>`).join("")+`</select></div>`);
  const ps=(s.profiles&&s.profiles.list||[]).length?[`<div class="row"><div class="grow name">${esc(T.profiles)}</div><select aria-label="${esc(T.profiles)}" data-p="1">`+
    s.profiles.list.map(p=>`<option ${p==s.profiles.current?"selected":""}>${esc(p)}</option>`).join("")+`</select></div>`]:[];
  $("#body").innerHTML=section(T.cards,cards)+section(T.switches,sws)+section(T.groups,gs)+section(T.profiles,ps);
}
let last="";
async function load(){if(busy)return;try{const r=await fetch("state",{cache:"no-store"});if(!r.ok)throw 0;const t=await r.text();$("#err").style.display="none";
  // (drawn again only when something changed, and not while a list is open)
  if(t==last||(document.activeElement&&document.activeElement.tagName=="SELECT"))return;last=t;render(JSON.parse(t))}
  catch(e){$("#err").textContent=T.offline;$("#err").style.display="block"}}
document.addEventListener("click",e=>{const a=e.target.closest("[data-a]");if(a){e.preventDefault();act(JSON.parse(a.dataset.a))}});
document.addEventListener("change",e=>{const t=e.target;if(t.dataset.g)act(["group",t.dataset.g,t.value]);if(t.dataset.p)act(["profile",t.value])});
$("#app").addEventListener("change",e=>act([e.target.checked?"on":"off"]));
$("#title").textContent=T.title;load();setInterval(load,2000);
</script></body></html>"##;

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn http(port: u16, req: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    #[test]
    fn page_state_and_actions() {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let srv =
            Server::start([127, 0, 0, 1].into(), port, Box::new(move |a| tx.lock().unwrap().send(a).unwrap())).unwrap();
        {
            let mut sh = srv.shared.lock().unwrap();
            sh.secret = "abcdef123456".into();
            sh.state = json!({"app_on": true}).to_string();
            sh.texts = texts();
        }
        let get = |p: &str| http(port, &format!("GET {p} HTTP/1.1\r\nHost: x\r\n\r\n"));
        assert!(get("/").starts_with("HTTP/1.1 404"));
        assert!(get("/abcdef123456").contains("Location: /abcdef123456/"));
        let page = get("/abcdef123456/");
        assert!(
            page.starts_with("HTTP/1.1 200") && page.contains("const T={\"title\"") && !page.contains("/*TEXTS*/"),
            "{}",
            &page[..200]
        );
        assert!(get("/abcdef123456/state").ends_with("{\"app_on\":true}"));
        let post = |body: &str| {
            http(
                port,
                &format!("POST /abcdef123456/do HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n{body}", body.len()),
            )
        };
        assert!(post(r#"{"args":["switch","Kill","on"]}"#).starts_with("HTTP/1.1 202"));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), ["switch", "Kill", "on"]);
        assert!(post(r#"{"args":["import","x","y"]}"#).starts_with("HTTP/1.1 400"), "not a dashboard command");
        assert!(rx.try_recv().is_err());
        assert!(
            http(port, "POST /wrong/do HTTP/1.1\r\nContent-Length: 2\r\n\r\n{}").starts_with("HTTP/1.1 404"),
            "the secret"
        );
    }
}
