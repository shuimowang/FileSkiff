//! Run with cargo run --example reveal -- "C:\Windows\notepad.exe".
//! Dependencies for another project: serde_json = "1".
use serde_json::Value;
use std::{
    env,
    os::windows::process::CommandExt,
    path::Path,
    process::{Command, Stdio},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args_os().skip(1);
    let path = args.next().ok_or("pass one absolute file path")?;
    if !Path::new(&path).is_absolute() {
        return Err("expected an absolute path".into());
    }
    // The second argument is an optional trusted executable. The third
    // confines the index to a sample directory in integration tests.
    let program = args.next().unwrap_or_else(|| "fileskiff.exe".into());
    let id = format!("rust-{}", std::process::id());
    let mut cmd = Command::new(program);
    cmd.arg("--select")
        .arg(&path)
        .args([
            "--reuse",
            "--wait-ready",
            "--timeout-ms",
            "5000",
            "--json",
            "--no-dialog",
            "--request-id",
            &id,
        ])
        .creation_flags(0x08000000) // CREATE_NO_WINDOW
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(scope) = args.next() {
        cmd.arg("--index-root").arg(scope);
    }
    let child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Could not start FileSkiff: {e}. No dispatch occurred.");
            return Err(e.into());
        }
    };
    // No retry on lost output or an unrecognized reply after spawn.
    let output = child.wait_with_output()?;
    let result: Value = serde_json::from_slice(&output.stdout)?;
    if result["requestId"] != id {
        return Err("response ID mismatch".into());
    }
    if !output.status.success() || result["ok"] != true || result["status"] != "ready" {
        let retry =
            !output.status.success() && result["ok"] == false && result["safeToRetry"] == true;
        return Err(format!("{} (safeToRetry={retry})", result["error"]).into());
    }
    println!("{result}");
    Ok(())
}
