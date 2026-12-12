use std::{env, io};

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=assets/FileSkiff.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("assets/FileSkiff.ico")
            .set_manifest_file("assets/app.manifest")
            .set("FileDescription", "FileSkiff")
            .set("ProductName", "FileSkiff");
        resource.compile()?;
    }
    Ok(())
}
