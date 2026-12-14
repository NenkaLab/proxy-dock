//! A Let's Encrypt certificate for the web dashboard (`instant-acme`): the domain must point at this PC.
//! HTTP-01 answers Let's Encrypt on port 80 for the moment it checks (the router must forward port 80 here);
//! DNS-01 puts a TXT record in the domain's Cloudflare zone with an API token, so no port has to be open.

use crate::dashcert::{self, Pem};
use crate::i18n::tr;
use instant_acme::{
    Account, AccountCredentials, AuthorizationStatus, ChallengeType, Identifier, LetsEncrypt, NewAccount, NewOrder,
    OrderStatus, RetryPolicy,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub enum Challenge {
    Http,
    /// a Cloudflare API token that may edit the zone's DNS
    Cloudflare(String),
}

#[derive(Clone, Debug)]
pub struct Order {
    /// the names, the first one the main one ("*.example.com" needs DNS-01)
    pub domains: Vec<String>,
    pub email: String,
    pub challenge: Challenge,
    /// Let's Encrypt's test service: certificates browsers do not trust, much higher limits
    pub staging: bool,
}

/// the names from the setting (commas or spaces between them)
pub fn domains(text: &str) -> Vec<String> {
    text.split([',', ' ', '\n'])
        .map(|s| s.trim().trim_end_matches('.').to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// The certificate in `dir` runs out within `days` (or there is none)
pub fn due(dir: &Path, days: u32) -> bool {
    let (c, _) = dashcert::own_paths(dir, "acme");
    std::fs::read_to_string(c)
        .ok()
        .and_then(|p| dashcert::info_pem(&p).ok())
        .is_none_or(|i| i.days_left() <= days as i64)
}

/// Gets a certificate and saves it in `dir` (where [`dashcert::load`] reads it); `progress` hears each step
pub fn issue(order: &Order, dir: &Path, progress: &(dyn Fn(String) + Sync)) -> Result<Pem, String> {
    if order.domains.is_empty() {
        return Err(tr("Enter the domain that points at this PC"));
    }
    if order.domains.iter().any(|d| d.starts_with("*.")) && order.challenge == Challenge::Http {
        return Err(tr("A wildcard domain needs the DNS check (Cloudflare)"));
    }
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    let pem = rt.block_on(run(order, dir, progress))?;
    let (c, k) = dashcert::own_paths(dir, "acme");
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    crate::tls::write_private(&k, pem.key.as_bytes()).map_err(|e| e.to_string())?;
    std::fs::write(&c, &pem.cert).map_err(|e| e.to_string())?;
    Ok(pem)
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

async fn account(order: &Order, dir: &Path) -> Result<Account, String> {
    let which = if order.staging { "staging" } else { "production" };
    let path = dir.join(format!("dashboard-acme-account-{which}.json"));
    if let Some(creds) =
        std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<AccountCredentials>(&t).ok())
        && let Ok(a) = Account::builder().map_err(err)?.from_credentials(creds).await
    {
        return Ok(a);
    }
    let url = if order.staging { LetsEncrypt::Staging.url() } else { LetsEncrypt::Production.url() };
    let contact = format!("mailto:{}", order.email.trim());
    let contacts: Vec<&str> = if order.email.trim().is_empty() { vec![] } else { vec![contact.as_str()] };
    let (a, creds) = Account::builder()
        .map_err(err)?
        .create(
            // (the user agreed to the terms in the settings before the button could be used)
            &NewAccount { contact: &contacts, terms_of_service_agreed: true, only_return_existing: false },
            url.to_owned(),
            None,
        )
        .await
        .map_err(err)?;
    std::fs::create_dir_all(dir).map_err(err)?;
    crate::tls::write_private(&path, serde_json::to_string(&creds).map_err(err)?.as_bytes()).map_err(err)?;
    Ok(a)
}

async fn run(order: &Order, dir: &Path, progress: &(dyn Fn(String) + Sync)) -> Result<Pem, String> {
    progress(tr("Let's Encrypt: signing in"));
    let account = account(order, dir).await?;
    let ids: Vec<Identifier> = order.domains.iter().map(|d| Identifier::Dns(d.clone())).collect();
    let mut o = account.new_order(&NewOrder::new(&ids)).await.map_err(err)?;
    // HTTP-01: the answers port 80 gives while Let's Encrypt checks; DNS-01: the records to take away after
    let answers: Arc<Mutex<HashMap<String, String>>> = Arc::default();
    let mut http80 = None;
    let mut records: Vec<(String, String)> = vec![];
    let result = async {
        let mut auths = o.authorizations();
        while let Some(a) = auths.next().await {
            let mut a = a.map_err(err)?;
            match a.status {
                AuthorizationStatus::Pending => {}
                AuthorizationStatus::Valid => continue,
                s => return Err(format!("Let's Encrypt: {s:?}")),
            }
            let name = match a.identifier().identifier {
                Identifier::Dns(d) => d.clone(),
                other => format!("{other:?}"),
            };
            match &order.challenge {
                Challenge::Http => {
                    let mut ch =
                        a.challenge(ChallengeType::Http01).ok_or_else(|| tr("Let's Encrypt offers no HTTP check"))?;
                    if http80.is_none() {
                        progress(tr("Let's Encrypt: answering on port 80"));
                        http80 = Some(serve_http01(answers.clone()).await?);
                    }
                    answers
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(ch.token.clone(), ch.key_authorization().as_str().to_string());
                    ch.set_ready().await.map_err(err)?;
                }
                Challenge::Cloudflare(token) => {
                    let mut ch =
                        a.challenge(ChallengeType::Dns01).ok_or_else(|| tr("Let's Encrypt offers no DNS check"))?;
                    let value = ch.key_authorization().dns_value();
                    let record = format!("_acme-challenge.{name}");
                    progress(tr("Let's Encrypt: adding the DNS record {name}").replace("{name}", &record));
                    let (t, r, v) = (token.clone(), record.clone(), value.clone());
                    let (zone, id) =
                        tokio::task::spawn_blocking(move || cloudflare_add(&t, &r, &v)).await.map_err(err)??;
                    records.push((zone, id));
                    progress(tr("Let's Encrypt: waiting for the DNS record to show"));
                    let (r, v) = (record.clone(), value.clone());
                    tokio::task::spawn_blocking(move || wait_txt(&r, &v, Duration::from_secs(180)))
                        .await
                        .map_err(err)??;
                    ch.set_ready().await.map_err(err)?;
                }
            }
        }
        progress(tr("Let's Encrypt: checking"));
        let status = o.poll_ready(&RetryPolicy::default()).await.map_err(err)?;
        if status != OrderStatus::Ready {
            let why = o
                .authorizations()
                .next()
                .await
                .and_then(Result::ok)
                .and_then(|a| a.challenges.iter().find_map(|c| c.error.as_ref().map(|e| format!("{e:?}"))))
                .unwrap_or_else(|| format!("{status:?}"));
            return Err(tr("Let's Encrypt could not check the domain: {why}").replace("{why}", &why));
        }
        progress(tr("Let's Encrypt: getting the certificate"));
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).map_err(err)?;
        let csr =
            rcgen::CertificateParams::new(order.domains.clone()).map_err(err)?.serialize_request(&key).map_err(err)?;
        o.finalize_csr(csr.der()).await.map_err(err)?;
        let chain = o.poll_certificate(&RetryPolicy::default()).await.map_err(err)?;
        Ok(Pem { cert: chain, key: key.serialize_pem() })
    }
    .await;
    if let Some(h) = http80 {
        h.abort();
    }
    if let Challenge::Cloudflare(token) = &order.challenge {
        for (zone, id) in records {
            let t = token.clone();
            let _ = tokio::task::spawn_blocking(move || cloudflare_delete(&t, &zone, &id)).await;
        }
    }
    result
}

/// port 80 answers `/.well-known/acme-challenge/<token>` until the task is stopped
async fn serve_http01(answers: Arc<Mutex<HashMap<String, String>>>) -> Result<tokio::task::JoinHandle<()>, String> {
    let l = tokio::net::TcpListener::bind(("0.0.0.0", 80)).await.map_err(|e| {
        format!("{}: {}", tr("Port 80 cannot be opened (another program uses it, or it is not allowed)"), e)
    })?;
    Ok(tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            let answers = answers.clone();
            tokio::spawn(async move {
                let svc = hyper::service::service_fn(move |req: http::Request<hyper::body::Incoming>| {
                    let answers = answers.clone();
                    async move {
                        let token = req.uri().path().strip_prefix("/.well-known/acme-challenge/").unwrap_or("");
                        let found = answers.lock().unwrap_or_else(|e| e.into_inner()).get(token).cloned();
                        let r = match found {
                            Some(body) => http::Response::builder()
                                .header("content-type", "application/octet-stream")
                                .body(http_body_util::Full::new(bytes::Bytes::from(body))),
                            None => http::Response::builder().status(404).body(http_body_util::Full::default()),
                        };
                        Ok::<_, std::convert::Infallible>(r.unwrap_or_default())
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(hyper_util::rt::TokioIo::new(s), svc)
                    .await;
            });
        }
    }))
}

const CF: &str = "https://api.cloudflare.com/client/v4";

fn cf_agent() -> ureq::Agent {
    crate::http::agent(crate::paths::APP_ID, Some(Duration::from_secs(20)))
}

/// the result of a Cloudflare call, or its error messages
fn cf_result(v: &Value) -> Result<&Value, String> {
    if v["success"] == json!(true) {
        return Ok(&v["result"]);
    }
    let msgs: Vec<String> =
        v["errors"].as_array().into_iter().flatten().filter_map(|e| e["message"].as_str().map(String::from)).collect();
    Err(format!("Cloudflare: {}", if msgs.is_empty() { tr("the call failed") } else { msgs.join("; ") }))
}

fn cf_call(token: &str, method: &str, path: &str, body: Option<Value>) -> Result<Value, String> {
    let agent = cf_agent();
    let url = format!("{CF}{path}");
    let auth = format!("Bearer {}", token.trim());
    let r = match (method, body) {
        ("POST", Some(b)) => agent
            .post(&url)
            .header("Authorization", &auth)
            .header("Content-Type", "application/json")
            .send(b.to_string()),
        ("DELETE", _) => agent.delete(&url).header("Authorization", &auth).call(),
        _ => agent.get(&url).header("Authorization", &auth).call(),
    };
    // (Cloudflare explains a refusal in the body: read it whatever the status)
    match r {
        Ok(mut resp) => serde_json::from_str(&resp.body_mut().read_to_string().map_err(err)?).map_err(err),
        Err(ureq::Error::StatusCode(c)) => Err(format!("Cloudflare: HTTP {c}")),
        Err(e) => Err(format!("Cloudflare: {e}")),
    }
}

/// the zones to try for a name: example.co.uk, then co.uk… (the longest that exists is the domain's zone)
fn zone_candidates(record: &str) -> Vec<String> {
    let name = record.trim_start_matches("_acme-challenge.").trim_start_matches("*.");
    let parts: Vec<&str> = name.split('.').collect();
    (0..parts.len().saturating_sub(1)).map(|i| parts[i..].join(".")).collect()
}

fn first_id(v: &Value) -> Option<String> {
    v.as_array()?.first()?["id"].as_str().map(String::from)
}

/// adds the TXT record: (zone id, record id)
fn cloudflare_add(token: &str, record: &str, value: &str) -> Result<(String, String), String> {
    let mut zone = None;
    for z in zone_candidates(record) {
        let v = cf_call(token, "GET", &format!("/zones?name={z}"), None)?;
        if let Some(id) = first_id(cf_result(&v)?) {
            zone = Some(id);
            break;
        }
    }
    let zone = zone.ok_or_else(|| tr("Cloudflare: no zone of this token holds the domain"))?;
    let body = json!({"type": "TXT", "name": record, "content": value, "ttl": 60, "comment": "ProxyDock ACME"});
    let v = cf_call(token, "POST", &format!("/zones/{zone}/dns_records"), Some(body))?;
    let id = cf_result(&v)?["id"].as_str().map(String::from).ok_or_else(|| tr("Cloudflare: no record id"))?;
    Ok((zone, id))
}

fn cloudflare_delete(token: &str, zone: &str, id: &str) -> Result<(), String> {
    cf_call(token, "DELETE", &format!("/zones/{zone}/dns_records/{id}"), None).and_then(|v| cf_result(&v).map(|_| ()))
}

/// the TXT values a public resolver gives for `name` (DNS over HTTPS, JSON)
fn txt_values(name: &str) -> Vec<String> {
    let url = format!("https://cloudflare-dns.com/dns-query?name={name}&type=TXT");
    let Ok(mut r) = cf_agent().get(&url).header("Accept", "application/dns-json").call() else { return vec![] };
    let v: Value = r.body_mut().read_to_string().ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    v["Answer"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["data"].as_str().map(|d| d.trim_matches('"').to_string()))
        .collect()
}

fn wait_txt(name: &str, value: &str, limit: Duration) -> Result<(), String> {
    let start = Instant::now();
    while start.elapsed() < limit {
        if txt_values(name).iter().any(|v| v == value) {
            // (other resolvers may be a moment behind)
            std::thread::sleep(Duration::from_secs(5));
            return Ok(());
        }
        std::thread::sleep(Duration::from_secs(5));
    }
    Err(tr("The DNS record did not show in time"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_zones_and_cloudflare_answers() {
        assert_eq!(domains(" pd.example.com, *.lan.example.com. "), ["pd.example.com", "*.lan.example.com"]);
        assert_eq!(
            zone_candidates("_acme-challenge.a.b.example.co.uk"),
            ["a.b.example.co.uk", "b.example.co.uk", "example.co.uk", "co.uk"]
        );
        assert_eq!(zone_candidates("_acme-challenge.example.com"), ["example.com"]);
        let ok = json!({"success": true, "result": [{"id": "z1"}]});
        assert_eq!(first_id(cf_result(&ok).unwrap()).as_deref(), Some("z1"));
        let bad = json!({"success": false, "errors": [{"code": 9109, "message": "Invalid access token"}]});
        assert_eq!(cf_result(&bad).unwrap_err(), "Cloudflare: Invalid access token");
        assert_eq!(first_id(&json!([])), None);
    }

    #[test]
    fn refuses_what_cannot_work() {
        let dir = std::env::temp_dir();
        let o = Order { domains: vec![], email: String::new(), challenge: Challenge::Http, staging: true };
        assert!(issue(&o, &dir, &|_| {}).is_err());
        let o = Order { domains: vec!["*.x.example".into()], ..o };
        assert!(issue(&o, &dir, &|_| {}).unwrap_err().contains("DNS"));
        assert!(due(&dir.join("proxydock-no-such-dir"), 30));
    }

    /// the HTTP-01 answerer (port 80 may be taken or not allowed: then only that is checked)
    #[test]
    fn http01_answers_tokens() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let answers: Arc<Mutex<HashMap<String, String>>> = Arc::default();
            answers.lock().unwrap().insert("tok".into(), "tok.thumb".into());
            let Ok(h) = serve_http01(answers).await else { return };
            let got = tokio::task::spawn_blocking(|| {
                let a = crate::http::agent("t", Some(Duration::from_secs(5)));
                let ok = a
                    .get("http://127.0.0.1/.well-known/acme-challenge/tok")
                    .call()
                    .unwrap()
                    .body_mut()
                    .read_to_string()
                    .unwrap();
                let missing = a.get("http://127.0.0.1/.well-known/acme-challenge/nope").call().is_err();
                (ok, missing)
            })
            .await
            .unwrap();
            assert_eq!(got, ("tok.thumb".to_string(), true));
            h.abort();
        });
    }
}
