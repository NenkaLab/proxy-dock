//! `routedock-ctl`: control the running RouteDock from a terminal or a script (see `routedock::ctl`)

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    routedock_core::cli::use_language();
    let (code, text) = routedock::ctl::send(&routedock_core::paths::config_path(), &args);
    if code == 0 {
        println!("{text}");
    } else {
        eprintln!("{text}");
    }
    std::process::exit(code);
}
