//! Writes app/icons/routedock.ico (the exe files' icon) and stopped.ico (a desktop shortcut's, while what it turns on
//! is off) from the drawing in `routedock::icon`.
//!     cargo run -p routedock --example make_ico

fn main() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("icons");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, look) in [("routedock.ico", "ok"), ("stopped.ico", "stopped")] {
        let path = dir.join(name);
        std::fs::write(&path, routedock::icon::ico(&[16, 20, 24, 32, 40, 48, 64, 256], look)).unwrap();
        println!("{}", path.display());
    }
}
