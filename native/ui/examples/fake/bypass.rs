//! Made-up direct line VMs for the window's settings (controller.rs `bypass_command`): nothing is made, started or
//! asked of Hyper-V.

use std::{
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use routedock_core::i18n::tr;
use serde_json::{Value, json};

pub type Vms = Arc<Mutex<Value>>;

fn health(tone: &str, state: &str, step: &str, details: &str) -> Value {
    json!({"tone": tone, "state_text": tr(state), "step": step, "details": details})
}

fn healthy() -> Value {
    let lines = [
        format!("{} 192.168.0.51/24 · {} 192.168.0.1", tr("Address"), tr("Gateway")),
        format!("MAC 00:15:5d:00:00:01 · {}", tr("Automatic (DHCP)")),
        format!("{} 61 / 200 MB", tr("Memory")),
        format!("{} · 9 ms", tr("Checked {time} ago").replace("{time}", "12s")),
    ];
    health("good", "Working", "", &lines.join("\n"))
}

fn vm(name: &str) -> Value {
    json!({"name": name, "label": name, "adapter": "Ethernet", "memory_mb": 200, "ip_mode": "dhcp", "address": "",
        "gateway": "", "dns": "", "ready": false, "enabled": true, "in_use": 0, "running": false,
        "auto_recover": true, "max_mbps": 0, "health": health("off", "Not running", "", "")})
}

/// (--no-hyperv: not available on this PC)
pub fn new() -> Vms {
    let none = std::env::args().any(|a| a == "--no-hyperv");
    // (--readme: the English names of the README's pictures)
    let readme = std::env::args().any(|a| a == "--readme");
    let (one, two) = if readme { ("Line 1", "Wi-Fi line") } else { ("직결 1", "Wi-Fi 회선") };
    let (mut a, mut b) = (vm(one), vm(two));
    for (k, v) in [("ready", json!(true)), ("running", json!(true)), ("health", healthy())] {
        a[k] = v.clone();
        b[k] = v;
    }
    b["adapter"] = json!("Wi-Fi 6");
    (b["ip_mode"], b["address"]) = (json!("static"), json!("192.168.0.52/24"));
    (b["gateway"], b["dns"]) = (json!("192.168.0.1"), json!("1.1.1.1, 8.8.8.8"));
    b["in_use"] = json!(2);
    b["max_mbps"] = json!(75);
    b["health"] = health("bad", "Gateway does not answer", "", &format!("{} 192.168.0.52/24", tr("Address")));
    Arc::new(Mutex::new(json!({"available": !none,
        "reason": if none { "이 PC에서는 Hyper-V를 쓸 수 없습니다 (시험용 문구)" } else { "" },
        "adapters": ["Ethernet", "Wi-Fi"], "memories": [200, 256, 384, 512, 768, 1024, 2048],
        "bandwidths": routedock_core::bypass::BANDWIDTH_MBPS, "keep_running": false, "working": false,
        "progress": "", "items": if none { json!([]) } else { json!([a, b]) }})))
}

/// One "bypass_…" command; `settings` is what goes with each change.
pub fn command(v: &Value, vms: &Vms, settings: &Value, send: &(impl Fn(Value) -> bool + Clone + Send + 'static)) {
    let name = v["name"].as_str().unwrap_or("").to_string();
    let tell = {
        let (vms, settings, send) = (vms.clone(), settings.clone(), send.clone());
        move || {
            let mut settings = settings.clone();
            settings["bypass"] = vms.lock().unwrap().clone();
            send(json!({"ev": "settings", "settings": settings}));
        }
    };
    let set = {
        let (vms, name) = (vms.clone(), name.clone());
        move |values: Value| {
            let mut all = vms.lock().unwrap();
            let item = all["items"].as_array_mut().unwrap().iter_mut().find(|i| i["name"] == name.as_str());
            if let (Some(item), Some(values)) = (item, values.as_object()) {
                values.iter().for_each(|(k, v)| item[k] = v.clone());
            }
        }
    };
    let working = {
        let vms = vms.clone();
        move |what: Option<String>| {
            let mut all = vms.lock().unwrap();
            all["working"] = json!(what.is_some());
            all["progress"] = json!(what.unwrap_or_default());
        }
    };
    let on = v["on"] == json!(true);
    match v["cmd"].as_str().unwrap_or("") {
        "bypass_keep" => vms.lock().unwrap()["keep_running"] = json!(on),
        "bypass_auto" => set(json!({"auto_recover": on})),
        "bypass_bandwidth" => set(json!({"max_mbps": v["mbps"]})),
        "bypass_add" => vms.lock().unwrap()["items"].as_array_mut().unwrap().push(vm(&name)),
        "bypass_set" => {
            // (a network card not agreed to yet: made anew)
            if v["adapter"].is_string() {
                set(json!({"ready": false}));
            }
            let mut values = v.clone();
            values.as_object_mut().unwrap().remove("cmd");
            set(values);
        }
        "bypass_check" => {
            set(json!({"health": health("busy", "Checking", "", "")}));
            thread::spawn({
                let tell = tell.clone();
                move || {
                    thread::sleep(Duration::from_secs(2));
                    set(json!({"health": healthy()}));
                    tell();
                }
            });
        }
        "bypass_prepare" if v["consent"] != json!(true) => {
            let all = vms.lock().unwrap();
            let item = all["items"].as_array().unwrap().iter().find(|i| i["name"] == name.as_str()).cloned();
            drop(all);
            let Some(item) = item else { return };
            send(json!({"ev": "bypass_consent", "name": name, "adapter": item["adapter"],
                "memory_mb": item["memory_mb"]}));
            return;
        }
        cmd @ ("bypass_prepare" | "bypass_enable" | "bypass_remove") => {
            let (cmd, tell, vms) = (cmd.to_string(), tell.clone(), vms.clone());
            working(Some(match cmd.as_str() {
                "bypass_prepare" => tr("Preparing..."),
                "bypass_remove" => tr("Removing the VM..."),
                _ if on => tr("Starting the VM \"{name}\"...").replace("{name}", &name),
                _ => tr("Stopping the VM \"{name}\"...").replace("{name}", &name),
            }));
            if cmd == "bypass_enable" {
                set(json!({"enabled": on, "in_use": 0}));
            }
            thread::spawn(move || {
                thread::sleep(Duration::from_secs(4));
                match cmd.as_str() {
                    "bypass_remove" => {
                        vms.lock().unwrap()["items"].as_array_mut().unwrap().retain(|i| i["name"] != name.as_str())
                    }
                    "bypass_enable" if !on => {
                        set(json!({"running": false, "health": health("off", "Not running", "", "")}))
                    }
                    _ => set(json!({"ready": true, "running": true, "health": healthy()})),
                }
                working(None);
                tell();
            });
        }
        // (bypass_refresh: as it is)
        _ => {}
    }
    tell();
}
