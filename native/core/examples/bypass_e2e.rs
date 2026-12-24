//! The VPN bypass end to end on this PC (Windows with Hyper-V; asks for UAC once, changes Hyper-V: run it only
//! when you mean to):
//!
//!     ROUTEDOCK_BYPASS_ADAPTER=Wi-Fi cargo run -p routedock-core --example bypass_e2e
//!
//! Prepares a VM of its own ([`NAME`]) on that network card (image from dist/bypass), runs a SOCKS5 card whose Direct
//! exit is that VM and a UDP forward card (DNS to 8.8.8.8 through it), prints what the exits see, tries a speed limit
//! and a restart, stops the cards (the VM stops with them) and removes the VM, and the switch RouteDock made when no
//! other VM is on it. Settings and disks go to temporary folders (ROUTEDOCK_HOME, ROUTEDOCK_BYPASS_DIR).
//!
//! ROUTEDOCK_BYPASS_ENGINE=qemu: the same in QEMU (no UAC, nothing changed in Hyper-V; needs Npcap and
//! dist/bypass/routedock-qemu-x64.zip and routedock-bypass-qemu-x64.zip), and going back.
//! ROUTEDOCK_BYPASS_ENGINE=auto: "Automatic" with a Hyper-V helper that has no administrator rights, so that Hyper-V
//! refuses and QEMU takes over (an account in "Hyper-V Administrators" would not be refused).
use routedock_core::bypass::{self, Consent, Instance, Store, hub};
use routedock_core::manager::{Events, Folders, Manager};
use routedock_core::singbox::helper::Launch;
use routedock_core::{config, graph, singbox};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

/// not the shared VM: in Hyper-V that is the one an installed RouteDock uses, and this would delete it
const NAME: &str = "E2E";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn card(id: &str, inbound: Value) -> Value {
    let g = graph::validate(&json!({
        "inbounds": [{"id": id, "name": id, "inbound": inbound, "target": "o"}],
        "outbounds": [{"id": "o", "outbound": {"type": "direct", "interface": bypass::iface_for(NAME)}}],
    }));
    Value::Object(graph::compile(&g).remove(0))
}

fn udp_dns(port: u16) -> String {
    let q = b"\x12\x34\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x07example\x03com\x00\x00\x01\x00\x01";
    let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    s.set_read_timeout(Some(std::time::Duration::from_secs(8))).unwrap();
    s.send_to(q, ("127.0.0.1", port)).unwrap();
    let mut buf = [0u8; 512];
    match s.recv_from(&mut buf) {
        Ok((n, _)) => format!("answer {n} bytes, {} records", u16::from_be_bytes([buf[6], buf[7]])),
        Err(e) => format!("no answer: {e}"),
    }
}

fn main() {
    let adapter = std::env::var("ROUTEDOCK_BYPASS_ADAPTER").unwrap_or_else(|_| "Wi-Fi".into());
    let engine = std::env::var("ROUTEDOCK_BYPASS_ENGINE").unwrap_or_default();
    let qemu = engine == "qemu" || engine == "auto";
    let tmp = std::env::temp_dir().join(format!("routedock-bypass-e2e-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    // SAFETY: set before any thread starts
    unsafe {
        std::env::set_var("ROUTEDOCK_HOME", tmp.join("home"));
        if std::env::var_os("ROUTEDOCK_BYPASS_DIR").is_none() {
            let dir = if cfg!(windows) && !qemu {
                PathBuf::from(r"C:\ProgramData\RouteDockBypassE2E")
            } else {
                tmp.join("bypass")
            };
            std::env::set_var("ROUTEDOCK_BYPASS_DIR", dir);
        }
        std::env::set_var("ROUTEDOCK_BYPASS_IMAGE", root().join("dist").join("bypass").join(bypass::IMAGE_NAME));
    }
    println!("available: {:?}", bypass::check());
    if qemu {
        hub::hub().lock().unwrap().set_mode(bypass::Mode::of(&engine)).unwrap();
        println!("available in QEMU: {:?}", bypass::check());
        #[cfg(windows)]
        {
            let t = Instant::now();
            let files = hub::get_qemu(&|p| println!("  {p}%"), &|| false).map_err(|_| "no QEMU").unwrap();
            hub::hub().lock().unwrap().install_qemu(&files).unwrap();
            println!("QEMU {} ({:.1}s): {:?}", hub::qemu_state(), t.elapsed().as_secs_f64(), bypass::check());
        }
    }
    println!("physical adapters: {:?}", bypass::physical_adapters());
    let mut inst = Instance::new(NAME, &adapter);
    // ROUTEDOCK_BYPASS_STATIC=<address/prefix>,<gateway>,<dns>: a fixed address instead of DHCP
    if let Ok(st) = std::env::var("ROUTEDOCK_BYPASS_STATIC") {
        let p: Vec<&str> = st.split(',').collect();
        inst.ip_mode = "static".into();
        inst.address = p[0].into();
        inst.gateway = p.get(1).copied().unwrap_or("").into();
        inst.dns = p.get(2).copied().unwrap_or("1.1.1.1").into();
    }
    inst.consent = Some(Consent { time: 0, adapter: adapter.clone() });
    let mut store = Store::load();
    store.put(inst.clone());
    store.save().unwrap();
    {
        let mut h = hub::hub().lock().unwrap();
        // (the helper next to this example: target/<profile>/examples/.. ; as root already: no prompt)
        let exe = std::env::current_exe().unwrap();
        let program =
            exe.parent().unwrap().parent().unwrap().join(format!("bypass_helper{}", std::env::consts::EXE_SUFFIX));
        let elevate = !qemu && !routedock_core::manager::is_admin();
        h.launch = Some(Launch { program, args: vec![bypass::helper::ARG.into()], elevate });
        let t = Instant::now();
        let r = h.prepare(&inst, &|m| println!("  {m}"));
        println!("what runs the VMs now: {:?}", bypass::check());
        println!("prepare: {r:?} ({:.1}s)", t.elapsed().as_secs_f64());
        if r.is_err() {
            println!("remove: {:?}", h.remove(NAME, !qemu));
            return;
        }
    }
    let exe = singbox::find(singbox::EXE, "", &[root()]).expect("bin/<platform>/sing-box");
    let g = config::validate_global(&json!({"singbox_path": exe.display().to_string()}));
    let events = Events {
        status: Arc::new(|id, st| println!("  [{id}] {st:?}")),
        log: Arc::new(|e| {
            if e.level != routedock_core::log::Level::Tcp {
                println!("  log: {}", e.message)
            }
        }),
    };
    let folders = Folders {
        run_dir: tmp.join("run"),
        cert_dir: tmp.join("certs"),
        ruleset_dir: tmp.join("rulesets"),
        force_hysteria: false,
        force_helper: None,
    };
    let m = Manager::with_folders(events, folders);
    let socks = card("socks", json!({"type": "socks5", "host": "127.0.0.1", "port": 27180}));
    let dns = card(
        "dns",
        json!({"type": "forward", "host": "127.0.0.1", "port": 27153, "fwd_host": "8.8.8.8", "fwd_port": 53, "fwd_network": "udp"}),
    );
    let t = Instant::now();
    println!("start socks card: {} ({:.1}s)", m.start(&socks, &g).recv().unwrap(), t.elapsed().as_secs_f64());
    let t = Instant::now();
    println!("start dns card (same VM): {} ({:.1}s)", m.start(&dns, &g).recv().unwrap(), t.elapsed().as_secs_f64());
    let curl = |args: &[&str]| {
        std::process::Command::new(if cfg!(windows) { "curl.exe" } else { "curl" })
            .args(args)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    };
    println!(
        "host (VPN): {}",
        curl(&["-s", "-m", "15", "https://am.i.mullvad.net/json"]).chars().take(120).collect::<String>()
    );
    for _ in 0..3 {
        let o = std::process::Command::new(if cfg!(windows) { "curl.exe" } else { "curl" })
            .args(["-sS", "-m", "15", "-x", "socks5h://127.0.0.1:27180", "https://am.i.mullvad.net/json"])
            .output()
            .unwrap();
        println!(
            "card (bypass): {} | {}",
            String::from_utf8_lossy(&o.stdout).chars().take(160).collect::<String>(),
            String::from_utf8_lossy(&o.stderr).trim()
        );
    }
    println!("UDP DNS through the bypass: {}", udp_dns(27153));
    println!(
        "speed: {}",
        curl(&[
            "-s",
            "-o",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
            "-m",
            "60",
            "-w",
            "%{speed_download} B/s",
            "-x",
            "socks5h://127.0.0.1:27180",
            "https://speed.cloudflare.com/__down?bytes=50000000"
        ])
    );
    for (_, m) in bypass::health::take_logs() {
        println!("  health: {m}");
    }
    println!("status: {:?}", hub::hub().lock().unwrap().status(NAME));
    let speed = |what: &str| {
        let out = curl(&[
            "-s",
            "-o",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
            "-m",
            "20",
            "-w",
            "%{speed_download}",
            "-x",
            "socks5h://127.0.0.1:27180",
            "https://speed.cloudflare.com/__down?bytes=10000000",
        ]);
        println!("{what}: {:.1} Mbps", out.parse::<f64>().unwrap_or(0.0) * 8.0 / 1e6);
    };
    hub::hub().lock().unwrap().bandwidth(NAME, 20).unwrap();
    speed("limited to 20 Mbps");
    hub::hub().lock().unwrap().bandwidth(NAME, 0).unwrap();
    let t = Instant::now();
    let r = hub::hub().lock().unwrap().restart(NAME, &inst.net_request());
    println!("restart: {:?} ({:.1}s)", r.map(|r| r["status"]["ip"].clone()), t.elapsed().as_secs_f64());
    speed("the same card after the restart");
    let other = if qemu { bypass::Mode::HyperV } else { bypass::Mode::Qemu };
    let body = std::env::temp_dir().join(format!("routedock-bypass-e2e-{}.bin", std::process::id()));
    std::fs::write(&body, vec![0u8; 10_000_000]).unwrap();
    let up = |what: &str| {
        let data = format!("@{}", body.display());
        let nul = if cfg!(windows) { "NUL" } else { "/dev/null" };
        let to = "https://speed.cloudflare.com/__up";
        let proxy = "socks5h://127.0.0.1:27180";
        let args = ["-s", "-o", nul, "-m", "20", "-w", "%{speed_upload}", "-x", proxy, "--data-binary", &data, to];
        println!("{what}: {:.1} Mbps", curl(&args).parse::<f64>().unwrap_or(0.0) * 8.0 / 1e6);
    };
    up("up, no limit");
    hub::hub().lock().unwrap().bandwidth(NAME, 20).unwrap();
    up("up, limited to 20 Mbps");
    let _ = std::fs::remove_file(&body);
    println!("changing over while a card runs: {:?}", hub::hub().lock().unwrap().set_mode(other));
    m.stop("dns").recv().unwrap();
    println!("in use after one card stopped: {}", hub::hub().lock().unwrap().in_use(NAME));
    m.stop("socks").recv().unwrap();
    println!("status after both stopped: {:?}", hub::hub().lock().unwrap().status(NAME).map(|v| v["vm"].clone()));
    println!("remove: {:?}", hub::hub().lock().unwrap().remove(NAME, !qemu));
    #[cfg(windows)]
    if qemu {
        println!("QEMU deleted: {:?}, {}", hub::hub().lock().unwrap().remove_qemu(), hub::qemu_state());
        println!("back to Hyper-V: {:?}", hub::hub().lock().unwrap().set_mode(bypass::Mode::HyperV));
    }
}
