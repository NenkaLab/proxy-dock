//! An OpenVPN server card: its own certificate authority, a certificate per device, and the device's .ovpn file.
//!
//! `ovpn_pki` (JSON text): the authority and the server's certificate and keys, made once per card.
//! `ovpn_peers` (JSON text): the devices, `[{"name", "cert", "key"}]`. The server takes only the certificates in this
//! list (by fingerprint), so a removed device is refused although its certificate has not run out.

use base64::Engine;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::net::IpAddr;

/// the server certificate's name, which the devices check
const SERVER_NAME: &str = "routedock-openvpn";
/// the tunnel's IPv6 network: takes the devices' IPv6 in, so none goes beside the VPN (the card refuses it, or sends
/// it on when [`ipv6`])
pub const V6_NETWORK: &str = "fd77:10:77::1/64";
const CA_NAME: &str = "RouteDock OpenVPN CA";

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

/// the card's authority and server keys (None: not made yet)
pub fn pki(ib: &Value) -> Option<Value> {
    let p: Value = serde_json::from_str(s(ib, "ovpn_pki")).ok()?;
    ["ca", "ca_key", "cert", "key", "tls_crypt"].iter().all(|k| !s(&p, k).is_empty()).then_some(p)
}

/// the card's devices
pub fn devices(ib: &Value) -> Vec<Value> {
    match serde_json::from_str::<Value>(s(ib, "ovpn_peers")) {
        Ok(Value::Array(a)) => a.into_iter().filter(|x| x["cert"].is_string() && x["key"].is_string()).collect(),
        _ => vec![],
    }
}

/// "udp" or "tcp"
pub fn network(ib: &Value) -> &'static str {
    if s(ib, "ovpn_network") == "tcp" { "tcp" } else { "udp" }
}

/// whether the devices may use IPv6 through the tunnel (else it is refused and names are answered with IPv4)
pub fn ipv6(ib: &Value) -> bool {
    s(ib, "ovpn_ipv6") == "allow"
}

/// The tunnel network of `ovpn_address`: IPv4, /16 to /29 (what an OpenVPN server hands out from). None: not valid.
pub fn address(ib: &Value) -> Option<&str> {
    let a = crate::py::strip(s(ib, "ovpn_address"));
    let ok = a.contains('/') && matches!(crate::py::ip_interface(a), Some((IpAddr::V4(_), 16..=29)));
    ok.then_some(a)
}

fn params(name: &str) -> Result<rcgen::CertificateParams, rcgen::Error> {
    let mut p = rcgen::CertificateParams::new(Vec::<String>::new())?;
    p.distinguished_name = rcgen::DistinguishedName::new();
    p.distinguished_name.push(rcgen::DnType::CommonName, name);
    let now = time::OffsetDateTime::now_utc();
    p.not_before = now - time::Duration::days(1);
    p.not_after = now + time::Duration::days(3650);
    Ok(p)
}

fn ca_params() -> Result<rcgen::CertificateParams, rcgen::Error> {
    let mut p = params(CA_NAME)?;
    p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
    p.key_usages = vec![rcgen::KeyUsagePurpose::KeyCertSign, rcgen::KeyUsagePurpose::CrlSign];
    Ok(p)
}

/// a certificate for `name` signed by the authority whose key is `ca_key`: (certificate, key) as PEM
fn issue(ca_key: &str, name: &str, purpose: rcgen::ExtendedKeyUsagePurpose) -> Result<(String, String), rcgen::Error> {
    // (the authority's name and key are all a signature takes from it)
    let issuer = rcgen::Issuer::new(ca_params()?, rcgen::KeyPair::from_pem(ca_key)?);
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
    let mut p = params(name)?;
    p.is_ca = rcgen::IsCa::ExplicitNoCa;
    p.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
    p.extended_key_usages = vec![purpose];
    p.use_authority_key_identifier_extension = true;
    let cert = p.signed_by(&key, &issuer)?;
    Ok((cert.pem(), key.serialize_pem()))
}

/// an OpenVPN static key (2048 bits): wraps the handshake, so the port answers nobody without it
fn static_key() -> String {
    let hex: Vec<String> = crate::util::random_bytes(256)
        .chunks(16)
        .map(|line| line.iter().map(|b| format!("{b:02x}")).collect::<String>())
        .collect();
    format!("-----BEGIN OpenVPN Static key V1-----\n{}\n-----END OpenVPN Static key V1-----\n", hex.join("\n"))
}

/// a new authority and server certificate, as the text of `ovpn_pki`
pub fn new_pki() -> Result<String, String> {
    let make = || -> Result<Value, rcgen::Error> {
        let ca_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256)?;
        let ca = ca_params()?.self_signed(&ca_key)?.pem();
        let ca_key = ca_key.serialize_pem();
        let (cert, key) = issue(&ca_key, SERVER_NAME, rcgen::ExtendedKeyUsagePurpose::ServerAuth)?;
        Ok(json!({"ca": ca, "ca_key": ca_key, "cert": cert, "key": key, "tls_crypt": static_key()}))
    };
    make().map(|v| v.to_string()).map_err(|e| e.to_string())
}

/// a new device `name` with a certificate of its own
pub fn new_device(ib: &Value, name: &str) -> Result<Value, String> {
    let p = pki(ib).ok_or_else(missing_keys)?;
    // (the certificate's name tells devices apart: two of the same name would push each other out)
    let id: String = crate::util::random_bytes(8).iter().map(|b| format!("{b:02x}")).collect();
    let (cert, key) = issue(s(&p, "ca_key"), &format!("device-{id}"), rcgen::ExtendedKeyUsagePurpose::ClientAuth)
        .map_err(|e| e.to_string())?;
    Ok(json!({"name": name, "cert": cert, "key": key}))
}

pub fn missing_keys() -> String {
    crate::i18n::tr("OpenVPN server: its keys are missing. Open the card's editor and save it")
}

/// SHA-256 of a PEM certificate, lower-case hex (None: not a certificate)
pub fn fingerprint(cert_pem: &str) -> Option<String> {
    let body: String = cert_pem.lines().map(str::trim).filter(|l| !l.starts_with("-----")).collect();
    let der = base64::engine::general_purpose::STANDARD.decode(body).ok().filter(|d| !d.is_empty())?;
    Some(Sha256::digest(der).iter().map(|b| format!("{b:02x}")).collect())
}

/// the .ovpn file of device `dev`, which reaches this PC at `host`
pub fn client_conf(ib: &Value, dev: &Value, host: &str) -> String {
    let p = pki(ib).unwrap_or(Value::Null);
    let udp = network(ib) == "udp";
    let mut lines = vec![
        "client".to_string(),
        "dev tun".into(),
        format!("proto {}", network(ib)),
        format!("remote {} {}", host.trim_matches(['[', ']']), ib["port"].as_i64().unwrap_or(0)),
        "resolv-retry infinite".into(),
        "nobind".into(),
        "persist-tun".into(),
        "remote-cert-tls server".into(),
        format!("verify-x509-name {SERVER_NAME} name"),
        "verb 3".into(),
    ];
    if udp {
        // (the server hears of the end at once; over TCP it sees the connection close)
        lines.push("explicit-exit-notify 1".into());
    }
    for (tag, text) in
        [("ca", s(&p, "ca")), ("cert", s(dev, "cert")), ("key", s(dev, "key")), ("tls-crypt", s(&p, "tls_crypt"))]
    {
        lines.push(format!("<{tag}>\n{}\n</{tag}>", text.trim()));
    }
    lines.join("\n") + "\n"
}

/// where devices reach the card: the address typed for them, else `lan_ip`
pub fn endpoint(ib: &Value, lan_ip: &str) -> String {
    match crate::py::strip(s(ib, "ovpn_endpoint")) {
        "" => lan_ip.to_string(),
        e => e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card() -> Value {
        json!({"type": "openvpn", "host": "0.0.0.0", "port": 1194, "ovpn_network": "udp",
               "ovpn_address": "10.77.0.1/24", "ovpn_pki": new_pki().unwrap()})
    }

    #[test]
    fn certificates_come_from_the_cards_authority() {
        use x509_parser::prelude::*;
        let ib = card();
        let p = pki(&ib).unwrap();
        let (a, b) = (new_device(&ib, "phone").unwrap(), new_device(&ib, "phone").unwrap());
        let ders: Vec<Vec<u8>> = [s(&p, "ca"), s(&p, "cert"), s(&a, "cert"), s(&b, "cert")]
            .iter()
            .map(|t| parse_x509_pem(t.as_bytes()).unwrap().1.contents)
            .collect();
        let certs: Vec<X509Certificate> = ders.iter().map(|d| X509Certificate::from_der(d).unwrap().1).collect();
        assert!(certs[0].is_ca() && !certs[1].is_ca() && !certs[2].is_ca());
        // (byte for byte the same name, or no client finds the authority)
        assert!(certs[1..].iter().all(|c| c.issuer().as_raw() == certs[0].subject().as_raw()));
        assert_ne!(certs[2].subject().to_string(), certs[3].subject().to_string(), "same name, still told apart");
        let usage = |c: &X509Certificate| {
            let e = c.extended_key_usage().unwrap().unwrap().value.clone();
            (e.server_auth, e.client_auth)
        };
        assert_eq!((usage(&certs[1]), usage(&certs[2])), ((true, false), (false, true)));
        let want: String = Sha256::digest(&ders[2]).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(fingerprint(s(&a, "cert")), Some(want));
        assert_eq!(fingerprint("nonsense!"), None);
        assert_eq!(fingerprint(""), None);
    }

    #[test]
    fn a_device_file_has_everything() {
        let mut ib = card();
        let d = new_device(&ib, "phone").unwrap();
        let c = client_conf(&ib, &d, "vpn.example.com");
        assert!(c.contains("\nproto udp\nremote vpn.example.com 1194\n") && c.contains("explicit-exit-notify"));
        for part in ["<ca>\n-----BEGIN CERT", "<cert>\n-----BEGIN CERT", "<key>\n-----BEGIN PRIVATE", "<tls-crypt>\n--"]
        {
            assert!(c.contains(part), "{part}");
        }
        let p = pki(&ib).unwrap();
        assert!(!c.contains(s(&p, "ca_key").trim()) && !c.contains(s(&p, "key").trim()), "the server's keys stay here");
        ib["ovpn_network"] = json!("tcp");
        let c = client_conf(&ib, &d, "[2001:db8::1]");
        assert!(c.contains("\nproto tcp\nremote 2001:db8::1 1194\n") && !c.contains("explicit-exit-notify"));
        // static key: 16 lines of 16 bytes
        assert_eq!(s(&p, "tls_crypt").lines().filter(|l| l.len() == 32).count(), 16);
    }

    #[test]
    fn tunnel_networks() {
        let ok = |a: &str| address(&json!({"ovpn_address": a})).is_some();
        assert!(ok("10.77.0.1/24") && ok(" 172.20.0.1/16 "));
        for bad in ["", "10.77.0.1", "10.77.0.1/30", "10.0.0.1/8", "fd77::1/64", "10.77.0.1/24, 10.78.0.1/24", "x"] {
            assert!(!ok(bad), "{bad}");
        }
    }

    #[test]
    fn unreadable_keys_and_devices_are_none() {
        assert!(pki(&json!({"ovpn_pki": ""})).is_none() && pki(&json!({"ovpn_pki": "{\"ca\": \"x\"}"})).is_none());
        assert!(devices(&json!({"ovpn_peers": "[{\"name\": \"x\"}]"})).is_empty());
        assert!(new_device(&json!({}), "x").is_err());
    }
}
