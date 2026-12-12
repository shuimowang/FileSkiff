use std::{env, io, path::PathBuf, process::Command};

// Build a console entry point with no external dependencies. The desktop
// binary carries it as a resource, so the portable download stays one EXE.
fn build_launcher() -> io::Result<()> {
    println!("cargo:rerun-if-changed=tools/fileskiff_command.rs");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("fileskiff_command.exe");
    let status = Command::new(env::var_os("RUSTC").unwrap())
        .arg("tools/fileskiff_command.rs")
        .args(["--edition=2024", "--target"])
        .arg(env::var_os("TARGET").unwrap())
        .args(["-Copt-level=z", "-Cpanic=abort", "-Cstrip=symbols", "-o"])
        .arg(output)
        .status()?;
    if !status.success() {
        return Err(io::Error::other(
            "Could not build the FileSkiff command launcher",
        ));
    }
    Ok(())
}

fn main() -> io::Result<()> {
    println!("cargo:rerun-if-changed=assets/FileSkiff.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        build_launcher()?;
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
