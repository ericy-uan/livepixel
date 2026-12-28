fn main() {
    println!("cargo:rerun-if-env-changed=WINDRES");
    println!("cargo:rerun-if-changed=LivePixel.ico");
    println!("cargo:rerun-if-changed=LivePixel.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    for (name, title) in [("livepixel", "LivePixel"), ("LivePixelSettings", "LivePixel Settings")] {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("LivePixel.ico")
            .set_manifest_file("LivePixel.manifest")
            .set("ProductName", "LivePixel")
            .set("FileDescription", title)
            .set("CompanyName", "LivePixel")
            .set("OriginalFilename", &format!("{name}.exe"));
        if let Err(err) = res.compile_for(name) {
            println!("cargo:warning=No resource compiler for {name}: {err}");
        }
    }
}
