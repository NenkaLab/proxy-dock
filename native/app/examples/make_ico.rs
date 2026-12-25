//! Writes app/icons/routedock.ico (the exe files' icon) and RouteDock.exe's further ones (desktop shortcuts, RouteDock's
//! files) from the drawing in `routedock::icon`.
//!     cargo run -p routedock --example make_ico

fn main() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("icons");
    std::fs::create_dir_all(&dir).unwrap();
    let further = routedock_core::progicon::ICONS.map(|(_, look)| (look, look));
    for (name, look) in [("routedock", "ok")].into_iter().chain(further) {
        let path = dir.join(format!("{name}.ico"));
        std::fs::write(&path, routedock::icon::ico(routedock::icon::SIZES, look)).unwrap();
        println!("{}", path.display());
    }
}
