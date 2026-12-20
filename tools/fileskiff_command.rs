//! Console-only forwarder, compiled by build.rs and installed on explicit opt-in.
//! The target path occupies one UTF-8 line, preserving spaces and punctuation.
//! Arguments are passed directly to the process without cmd.exe or a script.
use std::{
    env, fs,
    io::{self, Write},
    path::Path,
    process::{Command, ExitCode, Stdio},
};

// Preserve single-process dispatch for the common, existing local path.
// A failed probe uses the full parser so missing paths get a real exit code.
// Any automation switch, batch, alias or network path uses the CLI client.
fn quick_launch(args: &[std::ffi::OsString]) -> bool {
    let valid = |s: &std::ffi::OsStr| {
        let Some(value) = s.to_str() else {
            return false;
        };
        let p = Path::new(s);
        p.is_absolute()
            && value.as_bytes().get(1) == Some(&b':')
            && !value[2..].contains([':', '?', '*', '"'])
            && fs::symlink_metadata(p).is_ok()
    };
    let (arg, rest) = match args {
        [op, arg, rest @ ..]
            if matches!(op.to_str(), Some("--open" | "--select" | "--preview")) =>
        {
            (arg, rest)
        }
        _ => return false,
    };
    valid(arg)
        && match rest {
            [] => true,
            [flag, dir] if flag == "--index-root" => valid(dir) && Path::new(dir).is_dir(),
            _ => false,
        }
}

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
    let args: Vec<_> = env::args_os().skip(1).collect();
    let first = args.first().and_then(|v| v.to_str());
    // Let std::process duplicate only the handles explicitly requested.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(which: u32) -> isize;
        fn SetHandleInformation(handle: isize, mask: u32, flags: u32) -> i32;
    }
    for which in [-10i32, -11, -12] {
        unsafe {
            SetHandleInformation(GetStdHandle(which as u32), 1, 0);
        }
    }
    let mut command = Command::new(target);
    // A dedicated CLI child acknowledges dispatch. It does not own the GUI,
    // so waiting here never ties the caller's pipes to the desktop lifetime.
    let desktop = first.is_none()
        || quick_launch(&args)
        || matches!(first, Some("--uninstall" | "--gpui"))
        || (args.len() == 1 && matches!(first, Some("--maximized" | "--new-window")));
    if !desktop
        && !matches!(
            first,
            Some("--quicker-fm" | "--fm-launch" | "--query" | "--version" | "--help" | "-h" | "/?")
        )
    {
        command.arg("--cli");
    }
    command.args(&args);
    if !desktop {
        if args
            .iter()
            .take_while(|a| *a != "--")
            .any(|a| a == "--json")
            && !matches!(first, Some("--quicker-fm" | "--fm-launch"))
        {
            // An interrupted client may already have dispatched the request.
            // Never report a safe retry for a lost or malformed response.
            let client = command
                .stdin(Stdio::inherit())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()?;
            if let Ok(out) = client.wait_with_output()
                && let Some(code @ 0..=13) = out.status.code()
                && out.stdout.starts_with(b"{")
                && out.stdout.ends_with(b"}\n")
            {
                let _ = io::stdout().lock().write_all(&out.stdout);
                return Ok(ExitCode::from(code as u8));
            }
            return Ok(unavailable(false));
        }
        let status = command.status()?;
        return Ok(ExitCode::from(status.code().unwrap_or(8) as u8));
    }
    spawn_desktop(target)?;
    Ok(ExitCode::SUCCESS)
}

// No inherited handles for an ordinary GUI. In particular, a parent using
// Command::output may have passed its own parent's pipes to this launcher.
fn spawn_desktop(target: &Path) -> io::Result<()> {
    use std::{os::windows::ffi::OsStrExt, ptr::null};
    #[repr(C)]
    #[derive(Default)]
    struct Startup {
        size: u32,
        strings: [usize; 3],
        dimensions: [u32; 7],
        flags: u32,
        show: u16,
        reserved: u16,
        extra: usize,
        stdio: [usize; 3],
    }
    #[repr(C)]
    #[derive(Default)]
    struct Process {
        process: usize,
        thread: usize,
        pid: u32,
        tid: u32,
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCommandLineW() -> *const u16;
        fn CreateProcessW(
            exe: *const u16,
            line: *mut u16,
            process: *const u8,
            thread: *const u8,
            inherit: i32,
            flags: u32,
            environment: *const u8,
            dir: *const u16,
            startup: *const Startup,
            result: *mut Process,
        ) -> i32;
        fn CloseHandle(handle: usize) -> i32;
    }
    let name: Vec<u16> = target.as_os_str().encode_wide().chain([0]).collect();
    let mut line = Vec::new();
    let startup = Startup {
        size: size_of::<Startup>() as u32,
        flags: 0x100,
        ..Default::default()
    };
    let mut child = Process::default();
    // Preserve Windows' original quoting. lpApplicationName selects the
    // verified target, independently of argv[0]. No shell parses this data.
    unsafe {
        let mut ptr = GetCommandLineW();
        while *ptr != 0 {
            line.push(*ptr);
            ptr = ptr.add(1);
        }
        line.push(0);
        if CreateProcessW(
            name.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            0,
            0,
            null(),
            null(),
            &startup,
            &mut child,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        CloseHandle(child.thread);
        CloseHandle(child.process);
    }
    Ok(())
}

fn unavailable(safe: bool) -> ExitCode {
    let args: Vec<_> = env::args().skip(1).take_while(|v| v != "--").collect();
    if args.iter().any(|v| v == "--json") {
        let id = args
            .iter()
            .enumerate()
            .find_map(|(i, arg)| {
                let value = if arg == "--request-id" {
                    args.get(i + 1)?.as_str()
                } else {
                    arg.strip_prefix("--request-id=")?
                };
                (value.len() <= 128
                    && value
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_.:-".contains(&c)))
                .then_some(value)
            })
            .unwrap_or("");
        let reason = if safe {
            "Command target unavailable. Repair the command in Settings."
        } else {
            "FileSkiff exited without a valid receipt."
        };
        let _ = writeln!(
            io::stdout().lock(),
            r#"{{"ok":false,"requestId":"{id}","error":"launch_failed","message":"{reason}","safeToRetry":{safe}}}"#
        );
    } else {
        eprintln!(
            "FileSkiff: target unavailable. Repair the command in Settings > System integration."
        );
    }
    ExitCode::from(8)
}

fn main() -> ExitCode {
    run().unwrap_or_else(|_| unavailable(true))
}
