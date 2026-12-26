//! FileSkiff's own folder chooser used by mappings, monitors and exports.
//! This process is the caller, never a continuation of an unrelated host.
use super::{data, t};
use serde_json::Value;
use std::{
    path::Path,
    process::{Command, Output, Stdio},
    sync::{Arc, OnceLock},
};

pub(super) type Lease = OnceLock<std::process::ChildStdin>;

pub(super) fn choose(hint: &str, roots: &[String]) -> Result<Option<String>, String> {
    let lease = Arc::new(Lease::new());
    choose_for(hint, roots, Arc::downgrade(&lease))
}

pub(super) fn choose_for(
    hint: &str,
    roots: &[String],
    lifetime: std::sync::Weak<Lease>,
) -> Result<Option<String>, String> {
    let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    cmd.args([
        "--pick-folder",
        "--json",
        "--no-dialog",
        "--close-on-stdin-eof",
    ]);
    if !hint.is_empty() && allowed(hint, roots) {
        cmd.args(["--initial-dir", hint]);
    }
    for root in roots {
        cmd.args(["--index-root", root]);
    }
    for name in [
        "FILESKIFF_DIALOG_ORIGIN",
        "FILESKIFF_DIALOG_DIRECT",
        "FILESKIFF_DIALOG_RETURN",
        "FILESKIFF_DIALOG_APP",
    ] {
        cmd.env_remove(name);
    }
    if lifetime.strong_count() == 0 {
        return Ok(None);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    // wait_with_output closes the child's stdin. Keep the lease until exit;
    // if the parent process ends sooner, EOF dismisses the chooser.
    if let Some(pipe) = child.stdin.take()
        && let Some(owner) = lifetime.upgrade()
    {
        let _ = owner.set(pipe);
    }
    let output = child.wait_with_output().map_err(|e| e.to_string())?;
    receipt(output, roots)
}

fn allowed(path: &str, roots: &[String]) -> bool {
    if !data::in_scope(path, roots) || !Path::new(path).is_dir() {
        return false;
    }
    if roots.is_empty() {
        return true;
    }
    std::fs::canonicalize(path).is_ok_and(|dest| {
        roots
            .iter()
            .any(|root| std::fs::canonicalize(root).is_ok_and(|base| dest.starts_with(base)))
    })
}

fn receipt(output: Output, roots: &[String]) -> Result<Option<String>, String> {
    let reply: Value = serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    let paths = reply["paths"].as_array();
    if output.status.code() == Some(1)
        && reply["ok"] == false
        && reply["cancelled"] == true
        && paths.is_some_and(Vec::is_empty)
    {
        return Ok(None);
    }
    if output.status.success()
        && reply["ok"] == true
        && reply["cancelled"] == false
        && let Some([entry]) = paths.map(Vec::as_slice)
        && let Some(path) = entry.as_str()
        && allowed(path, roots)
    {
        return Ok(Some(path.to_owned()));
    }
    Err(reply["message"]
        .as_str()
        .unwrap_or(t("请选择有效的文件夹。", "Choose an existing folder."))
        .to_string())
}

#[cfg(test)]
mod tests {
    use super::{Output, receipt};
    use serde_json::json;
    use std::os::windows::process::ExitStatusExt;
    #[test]
    fn folder_results_require_one_directory_in_scope_or_explicit_cancel() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("Selected 目录");
        std::fs::create_dir(&folder).unwrap();
        let file = folder.join("file.txt");
        std::fs::write(&file, b"a").unwrap();
        let roots = [folder.to_str().unwrap().to_owned()];
        let result = |code, ok, cancelled, paths| {
            receipt(
                Output {
                    status: std::process::ExitStatus::from_raw(code),
                    stdout: serde_json::to_vec(
                        &json!({"ok":ok,"cancelled":cancelled,"paths":paths}),
                    )
                    .unwrap(),
                    stderr: Vec::new(),
                },
                &roots,
            )
        };
        assert_eq!(
            result(0, true, false, json!([folder])).unwrap().as_deref(),
            folder.to_str()
        );
        assert_eq!(result(1, false, true, json!([])).unwrap(), None);
        assert!(result(0, true, true, json!([folder])).is_err());
        assert!(result(1, false, true, json!([folder])).is_err());
        assert!(result(3, true, false, json!([folder])).is_err());
        for paths in [
            json!([]),
            json!([folder, folder]),
            json!([file]),
            json!([temp.path()]),
            json!([".."]),
        ] {
            assert!(result(0, true, false, paths).is_err());
        }
    }
}
