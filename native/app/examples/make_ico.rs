//! Writes app/icons/routedock.ico (the exe files' icon) from the drawing in `routedock::icon`.
//!     cargo run -p routedock --example make_ico

fn main() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("icons").join("routedock.ico");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, routedock::icon::ico(&[16, 20, 24, 32, 40, 48, 64, 256])).unwrap();
    println!("{}", path.display());
}
