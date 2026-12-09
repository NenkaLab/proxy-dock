//! `proxydock-ctl`: control the running ProxyDock from a terminal or a script (see `proxydock::ctl`)

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (code, text) = proxydock::ctl::send(&proxydock_core::paths::config_path(), &args);
    if code == 0 {
        println!("{text}");
    } else {
        eprintln!("{text}");
    }
    std::process::exit(code);
}
