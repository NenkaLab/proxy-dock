//! ProxyDock core: everything that is not drawing a window. Ported from the Python app (`proxydock/`) module by
//! module; each Rust module names the Python one it replaces, and its behaviour is checked against that one.
#![recursion_limit = "256"] // json! of the outbound defaults

pub mod archive;
pub mod bypass;
pub mod certinfo;
pub mod checks;
pub mod clash;
pub mod colors;
pub mod config;
pub mod dns;
pub mod edit;
pub mod form;
pub mod fullimport;
pub mod graph;
pub mod http;
pub mod i18n;
pub mod ids;
pub mod ipver;
pub mod links;
pub mod log;
pub mod manager;
pub mod net;
pub mod netinfo;
pub mod netwatch;
pub mod pac;
pub mod paths;
pub mod platform;
pub mod probe;
pub mod profiles;
pub mod py;
pub mod ruletest;
pub mod schedule;
pub mod secret;
pub mod singbox;
pub mod snippets;
pub mod subscription;
pub mod subserve;
pub mod sync;
pub mod theme;
pub mod tls;
pub mod transport;
pub mod update;
pub mod usage;
pub mod util;
pub mod webui;
pub mod wg;
