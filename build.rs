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

// The GUI entry has its own subsystem. Keep the command-line helper separate
// so redirected output and exit codes continue to work in cmd and PowerShell.
fn build_desktop_entry() -> io::Result<()> {
    println!("cargo:rerun-if-changed=tools/fileskiff_desktop.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut rustc = Command::new(env::var_os("RUSTC").unwrap());
    rustc
        .arg("tools/fileskiff_desktop.rs")
        .args(["--edition=2024", "--target"])
        .arg(env::var_os("TARGET").unwrap())
        .args(["-Copt-level=z", "-Cpanic=abort", "-Cstrip=symbols"]);
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        rustc.arg(format!("-Clink-arg={}", out.join("main_res.res").display()));
    }
    let status = rustc
        .arg("-o")
        .arg(out.join("fileskiff_desktop.exe"))
        .status()?;
    if !status.success() {
        return Err(io::Error::other(
            "Could not build the FileSkiff desktop launcher",
        ));
    }
    Ok(())
}

// The English keys are shared by all supported translations. Grouping them
// separately also improves compression of the text in each language.
fn write_table<'a>(
    file: PathBuf,
    rows: impl ExactSizeIterator<Item = &'a String>,
) -> io::Result<()> {
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write;
    let count = rows.len();
    let mut payload = Vec::new();
    for text in rows {
        assert!(
            !text.is_empty() && !text.contains('\0'),
            "Invalid entry in {file:?}"
        );
        payload.extend_from_slice(text.as_bytes());
        payload.push(0);
    }
    assert!(
        (1..=65535).contains(&count) && payload.len() <= 8 * 1024 * 1024,
        "Language table too large: {file:?}"
    );
    let mut out = (payload.len() as u32).to_le_bytes().to_vec();
    out.extend_from_slice(&(count as u32).to_le_bytes());
    let mut encoder = ZlibEncoder::new(out, Compression::best());
    encoder.write_all(&payload)?;
    std::fs::write(file, encoder.finish()?)
}

fn build_languages() -> io::Result<()> {
    use std::{collections::BTreeMap, fs};
    println!("cargo:rerun-if-changed=locales");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let mut keys = None;
    for file in fs::read_dir("locales")? {
        let path = file?.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let strings: BTreeMap<String, String> = serde_json::from_slice(&fs::read(&path)?)?;
        let current: Vec<_> = strings.keys().cloned().collect();
        assert_eq!(
            &current,
            keys.get_or_insert_with(|| current.clone()),
            "Mismatched keys in {path:?}"
        );
        for (key, value) in &strings {
            assert!(
                !value.trim().is_empty(),
                "Empty translation for {key} in {path:?}"
            );
            let tokens = |s: &str| {
                s.split('{')
                    .skip(1)
                    .map(|rest| {
                        rest.split_once('}')
                            .expect("Unmatched placeholder")
                            .0
                            .to_owned()
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(
                tokens(key),
                tokens(value),
                "Placeholder mismatch for {key} in {path:?}"
            );
        }
        write_table(
            out.join(path.file_name().unwrap()).with_extension("z"),
            strings.values(),
        )?;
    }
    let keys =
        keys.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No language catalogs"))?;
    write_table(out.join("messages.z"), keys.iter())
}

fn main() -> io::Result<()> {
    build_languages()?;
    println!("cargo:rerun-if-changed=tools/index_service");
    let helper = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("FileSkiffIndex.exe");
    let built = Command::new(env::var_os("RUSTC").unwrap())
        .arg("tools/index_service/main.rs")
        .args([
            "--crate-name",
            "fileskiff_index",
            "--edition=2024",
            "--target",
        ])
        .arg(env::var_os("TARGET").unwrap())
        .args(["-Copt-level=s", "-Cpanic=abort", "-Cstrip=symbols", "-o"])
        .arg(helper)
        .status()?;
    if !built.success() {
        return Err(io::Error::other(
            "Could not build the optional index service",
        ));
    }
    println!("cargo:rerun-if-changed=assets/FileSkiff.ico");
    // gpui_platform links one Windows manifest (PerMonitorV2 + comctl32 v6).
    // Keep FileSkiff's own icon, string table and version resource separate.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("assets/FileSkiff.ico")
            .set("FileDescription", "FileSkiff")
            .set("ProductName", "FileSkiff");
        resource.append_rc_content("STRINGTABLE\nBEGIN\n    101 \"FileSkiff\"\nEND");
        resource.compile()?;
        build_launcher()?;
        build_desktop_entry()?;
    }
    Ok(())
}
