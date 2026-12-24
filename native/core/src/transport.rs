//! The transports VLESS / VMess / Trojan can run over: one table for the editor, share links, Clash and the engine.

use serde_json::{Map, Value, json};

/// (value, name) in the editor's order
pub const KINDS: [(&str, &str); 6] = [
    ("tcp", "TCP"),
    ("ws", "WebSocket"),
    ("grpc", "gRPC"),
    ("httpupgrade", "HTTPUpgrade"),
    ("http", "HTTP/2"),
    ("quic", "QUIC"),
];

/// One of [`KINDS`] (as the block stores it)
pub fn known(kind: &str) -> bool {
    KINDS.iter().any(|k| k.0 == kind)
}

/// the transport has a path (gRPC: the service name)
pub fn has_path(kind: &str) -> bool {
    matches!(kind, "ws" | "grpc" | "httpupgrade" | "http")
}

/// the transport has a host name (sent in the HTTP Host header)
pub fn has_host(kind: &str) -> bool {
    matches!(kind, "ws" | "httpupgrade" | "http")
}

/// The block's transport fields for `kind` as a share link or Clash names it ("" / "raw" = TCP, "h2" = HTTP/2);
/// None when it is not one of [`KINDS`]. An empty path is "/" where the path is a URL path.
pub fn fields(kind: &str, path: &str, host: &str) -> Option<Map<String, Value>> {
    let kind = match kind.to_lowercase().as_str() {
        "" | "raw" | "tcp" => "tcp".to_string(),
        "h2" => "http".to_string(),
        k => k.to_string(),
    };
    if !known(&kind) {
        return None;
    }
    let mut m = Map::new();
    m.insert("transport".into(), json!(kind));
    if has_path(&kind) {
        let path = if path.is_empty() && kind != "grpc" { "/" } else { path };
        m.insert("transport_path".into(), json!(path));
    }
    if has_host(&kind) {
        m.insert("transport_host".into(), json!(host));
    }
    Some(m)
}

/// The sing-box name of a Shadowsocks plugin as links and Clash write it (obfs, simple-obfs, obfs-local,
/// v2ray-plugin); None for the ones sing-box does not have
pub fn ss_plugin(name: &str) -> Option<&'static str> {
    match name.trim().to_lowercase().as_str() {
        "obfs" | "obfs-local" | "simple-obfs" => Some("obfs-local"),
        "v2ray-plugin" => Some("v2ray-plugin"),
        // (not a sing-box plugin: a ShadowTLS outbound the Shadowsocks one goes through)
        "shadow-tls" | "shadowtls" => Some("shadow-tls"),
        _ => None,
    }
}

/// `key=value;flag;...` plugin options (SIP003) as a map (a flag: "")
pub fn plugin_opts(text: &str) -> std::collections::BTreeMap<String, String> {
    text.split(';')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (k.trim().to_lowercase(), v.trim().to_string()),
            None => (p.to_lowercase(), String::new()),
        })
        .collect()
}

/// plugin options without their password
pub fn plugin_opts_without_password(text: &str) -> String {
    let secret = |p: &str| p.split('=').next().unwrap_or("").trim().eq_ignore_ascii_case("password");
    text.split(';').filter(|p| !secret(p)).collect::<Vec<_>>().join(";")
}

/// sing-box's `transport` of an outbound (None for TCP)
pub fn singbox(ob: &Value) -> Option<Value> {
    let text = |k: &str| ob.get(k).and_then(Value::as_str).map(str::trim).unwrap_or("");
    let path = match text("transport_path") {
        "" => "/",
        p => p,
    };
    let host = text("transport_host");
    let kind = text("transport");
    let mut d = match kind {
        "ws" => json!({"type": "ws", "path": path}),
        "grpc" => return Some(json!({"type": "grpc", "service_name": text("transport_path")})),
        "httpupgrade" => json!({"type": "httpupgrade", "path": path}),
        "http" => json!({"type": "http", "path": path}),
        "quic" => return Some(json!({"type": "quic"})),
        _ => return None,
    };
    if !host.is_empty() {
        match kind {
            "ws" => d["headers"] = json!({"Host": host}),
            "httpupgrade" => d["host"] = json!(host),
            // HTTP/2: one of these hosts at random
            _ => {
                let hosts: Vec<&str> = host.split(',').map(str::trim).filter(|h| !h.is_empty()).collect();
                d["host"] = json!(hosts);
            }
        }
    }
    Some(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_names_and_engine_form() {
        assert_eq!(Value::Object(fields("", "", "").unwrap()), json!({"transport": "tcp"}));
        assert_eq!(
            Value::Object(fields("WS", "", "cdn").unwrap()),
            json!({"transport": "ws", "transport_path": "/", "transport_host": "cdn"})
        );
        assert_eq!(fields("h2", "/x", "a.com").unwrap()["transport"], "http");
        assert_eq!(fields("grpc", "", "").unwrap()["transport_path"], "");
        assert!(fields("grpc", "svc", "h").unwrap().get("transport_host").is_none());
        assert!(fields("kcp", "", "").is_none());
        assert!(fields("xhttp", "", "").is_none());
        assert_eq!(ss_plugin("ShadowTLS"), Some("shadow-tls"));
        let o = plugin_opts("host=www.example.com; password=p=w ;version=3;tls");
        assert_eq!(
            (o["host"].as_str(), o["password"].as_str(), o["version"].as_str()),
            ("www.example.com", "p=w", "3")
        );
        assert_eq!(o["tls"], "");

        assert_eq!(singbox(&json!({"transport": "tcp"})), None);
        assert_eq!(
            singbox(&json!({"transport": "ws", "transport_path": "", "transport_host": "cdn"})),
            Some(json!({"type": "ws", "path": "/", "headers": {"Host": "cdn"}}))
        );
        assert_eq!(
            singbox(&json!({"transport": "httpupgrade", "transport_path": "/u", "transport_host": "h"})),
            Some(json!({"type": "httpupgrade", "path": "/u", "host": "h"}))
        );
        assert_eq!(
            singbox(&json!({"transport": "http", "transport_path": "/p", "transport_host": "a.com, b.com"})),
            Some(json!({"type": "http", "path": "/p", "host": ["a.com", "b.com"]}))
        );
        assert_eq!(singbox(&json!({"transport": "quic", "transport_path": "x"})), Some(json!({"type": "quic"})));
        assert_eq!(
            singbox(&json!({"transport": "grpc", "transport_path": "svc"})),
            Some(json!({"type": "grpc", "service_name": "svc"}))
        );
    }
}
