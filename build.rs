fn main() {
    println!("cargo:rerun-if-changed=assets/music-tools.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/music-tools.ico");
        resource.set("ProductName", "Partlantern");
        resource.set("FileDescription", "Partlantern");
        resource
            .compile()
            .expect("embed the Windows application icon");
    }
}
