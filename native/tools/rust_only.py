"""What the Rust app has that the Python reference (pyapp.PY_REF) never had, for the parity tools to leave out
before comparing: settings added since, messages reworded since, share link schemes added since. Everything
else must still match.

    import rust_only
    rust_only.strip(value, lang)        # both sides, before comparing
"""
import json
import os
import re

import pyapp

# settings keys added since (outbound blocks, the global settings)
KEYS = {
    "theme_color", "flow_fins", "log_mask",
    "ss_plugin", "ss_plugin_opts",
    "sub_used", "sub_total", "sub_expire", "sub_ua",
}

# messages reworded since: (the Python app's English text, the Rust app's)
RENAMED = [
    ("Choose the transport (TCP, WebSocket or gRPC)", "Choose a transport"),
    ("Transport '{value}' is not supported (TCP, WebSocket and gRPC are)", "Transport '{value}' is not supported"),
    ("Not a share link (vless://, vmess://, trojan://, tuic://, ss:// or hysteria2://)",
     "Not a share link (vless://, vmess://, trojan://, anytls://, tuic://, ss://, hysteria2://, socks:// or http(s)://)"),
]

# share link schemes the Python app did not read
SCHEMES = ("anytls://", "socks://", "socks5://", "http://", "https://", "hysteria://")

_RUST_LOCALES = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "locales")
_PY_LOCALES = os.path.join(pyapp.PY_ROOT, "proxydock", "locales")
_texts = {}


def _table(folder, lang):
    path = os.path.join(folder, f"{lang}.json")
    if lang == "en" or not os.path.isfile(path):
        return {}
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def _renamed(lang):
    """every wording of each reworded message (both apps, English and `lang`) as a pattern (its placeholders
    match anything) -> the message's number"""
    if lang not in _texts:
        py, rs = _table(_PY_LOCALES, lang), _table(_RUST_LOCALES, lang)
        out = {}
        for i, (old, new) in enumerate(RENAMED):
            for t in (old, new, py.get(old), rs.get(new)):
                if t:
                    out[t] = i
        # (longest first: one wording may contain another)
        _texts[lang] = [(re.compile(re.sub(r"\\\{\w+\\\}", "(.*?)", re.escape(t))), i)
                        for t, i in sorted(out.items(), key=lambda kv: -len(kv[0]))]
    return _texts[lang]


def _text(s, lang):
    for pattern, i in _renamed(lang):
        s = pattern.sub(lambda m, i=i: f"<reworded {i}: {'|'.join(m.groups())}>", s)
    # (JSON kept in a string, such as a subscription's server list)
    if s[:1] in "[{":
        try:
            v = json.loads(s)
        except ValueError:
            return s
        return json.dumps(strip(v, lang), ensure_ascii=False)
    return s


def strip(v, lang="en"):
    """`v` without the Rust-only keys, with reworded messages made the same (a copy)"""
    if isinstance(v, dict):
        return {k: strip(x, lang) for k, x in v.items() if k not in KEYS}
    if isinstance(v, list):
        return [strip(x, lang) for x in v]
    if isinstance(v, str):
        return _text(v, lang)
    return v


def new_scheme(text):
    """a link or subscription text that has a share link the Python app could not read"""
    low = text.lower()
    if any(s in low for s in SCHEMES):
        return True
    try:
        import base64
        raw = base64.b64decode(text.strip() + "=" * (-len(text.strip()) % 4), validate=False).decode("utf-8", "ignore")
    except ValueError:
        return False
    return any(s in raw.lower() for s in SCHEMES)


def singbox(item):
    """the parts of the Rust app's config the Python app never had (features added since): dropped before comparing"""
    cfg = item.get("config") if isinstance(item, dict) else None
    rules = ((cfg or {}).get("route") or {}).get("rules")
    if not isinstance(rules, list):
        return
    reasons = item.get("reasons")
    keep = [i for i, r in enumerate(rules)
            # a Direct exit's IP version (3.6): the name looked up with that strategy first
            if not (isinstance(r, dict) and r.get("action") == "resolve" and "strategy" in r)]
    cfg["route"]["rules"] = [rules[i] for i in keep]
    if isinstance(reasons, list) and len(reasons) == len(rules):
        item["reasons"] = [reasons[i] for i in keep]
