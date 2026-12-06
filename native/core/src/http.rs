//! Plain HTTPS GETs (rule-sets, sing-box releases, subscriptions; app updates use [`agent`]).

use std::time::Duration;

/// GET `url` with the ProxyDock user agent; `accept` sets the Accept header ("" = none). At most `limit` bytes.
pub fn get(url: &str, accept: &str, timeout: Duration, limit: u64) -> Result<Vec<u8>, String> {
    get_as(url, accept, "ProxyDock", &[], timeout, limit).map(|(body, _)| body)
}

/// an HTTP client with this user agent that gives up after `timeout` in all
pub fn agent(user_agent: &str, timeout: Option<Duration>) -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(timeout).user_agent(user_agent).build().into()
}

/// [`get`] with another user agent, and the values of the response headers named in `want` ("" when missing)
pub fn get_as(
    url: &str,
    accept: &str,
    user_agent: &str,
    want: &[&str],
    timeout: Duration,
    limit: u64,
) -> Result<(Vec<u8>, Vec<String>), String> {
    let mut req = agent(user_agent, Some(timeout)).get(url);
    if !accept.is_empty() {
        req = req.header("Accept", accept);
    }
    let mut r = req.call().map_err(|e| e.to_string())?;
    let headers =
        want.iter().map(|h| r.headers().get(*h).and_then(|v| v.to_str().ok()).unwrap_or("").to_string()).collect();
    let body = r.body_mut().with_config().limit(limit).read_to_vec().map_err(|e| e.to_string())?;
    Ok((body, headers))
}
