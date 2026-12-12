//! Console-only forwarder, compiled by build.rs and installed on explicit opt-in.
//! The target path occupies one UTF-8 line, preserving spaces and punctuation.
//! Arguments are passed directly to the process without cmd.exe or a script.
use std::{
    env, fs, io,
    path::Path,
    process::{Command, ExitCode, Stdio},
};

fn run() -> io::Result<ExitCode> {
    let here = env::current_exe()?;
    let config_path = here.with_file_name("fileskiff.target");
    let invalid = || io::Error::other("Invalid FileSkiff command target");
    if fs::symlink_metadata(&config_path)?.len() > 262144 {
        return Err(invalid());
    }
    let config = fs::read_to_string(config_path)?;
    let lines: Vec<_> = config.lines().collect();
    let [signature, path, hash, origin, dir, owned] = lines.as_slice() else {
        return Err(invalid());
    };
    let target = Path::new(path);
    if !matches!(*signature, "FileSkiff.Command/2" | "FileSkiff.Command/1")
        || hash.len() != 64
        || !hash.bytes().all(|b| b.is_ascii_hexdigit())
        || !matches!(
            *origin,
            "absent" | "empty" | "delimited" | "appended" | "external"
        )
        || !matches!(*owned, "0" | "1")
        || !target.is_absolute()
        || !target
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        || here.parent() != Some(Path::new(dir))
    {
        return Err(invalid());
    }
    let dest = fs::canonicalize(target)?;
    let this = fs::canonicalize(&here)?;
    if dest.parent() == this.parent()
        || dest
            .to_string_lossy()
            .eq_ignore_ascii_case(&this.to_string_lossy())
    {
        return Err(invalid());
    }
    let mut args = env::args_os().skip(1).peekable();
    let wait = matches!(
        args.peek().and_then(|s| s.to_str()),
        Some("--quicker-fm" | "--query" | "--version" | "--help" | "-h" | "/?")
    );
    let mut command = Command::new(target);
    command.args(args);
    if wait {
        let mut child = command.spawn()?;
        return Ok(ExitCode::from(child.wait()?.code().unwrap_or(1) as u8));
    }
    // Don't hold the invoking shell's output pipe open for the lifetime of a GUI window.
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(ExitCode::SUCCESS)
}

fn main() -> ExitCode {
    run().unwrap_or_else(|e| {
        eprintln!(
            "FileSkiff: {e}. Open the app and repair the command in Settings > System integration."
        );
        ExitCode::FAILURE
    })
}
