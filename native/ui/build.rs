fn main() {
    // the exe file's icon in Explorer and the taskbar (as ../app/build.rs)
    println!("cargo:rerun-if-changed=app.rc");
    println!("cargo:rerun-if-changed=../app/icons/proxydock.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile("app.rc", embed_resource::NONE).manifest_optional().unwrap();
    }
}
