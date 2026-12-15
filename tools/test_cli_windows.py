"""Interactive Windows smoke test for the compiled CLI and desktop (Python 3.10+).

Run with two absolute paths: the main FileSkiff.exe and the embedded command
forwarder built by build.rs (or the matching installed Commands/fileskiff.exe).
The copies run with an isolated profile and a private index scope.
"""
import concurrent.futures
import ctypes
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import uuid


def exercise(work: Path, application: Path, launcher: Path):
    app = work / "App" / "FileSkiff.exe"
    cli = work / "Commands" / "fileskiff.exe"
    scope = work / "Samples"
    profile = work / "Profile"
    for location in (cli.parent, app.parent, profile, scope / "A", scope / "B"):
        location.mkdir(parents=True)
    shutil.copyfile(application, app)
    shutil.copyfile(launcher, cli)
    digest = hashlib.sha256(cli.read_bytes()).hexdigest()
    cli.with_suffix(".target").write_text(
        f"FileSkiff.Command/2\n{app}\n{digest}\nabsent\n{cli.parent}\n1\n", encoding="utf-8"
    )
    env = dict(os.environ, LOCALAPPDATA=str(profile))
    env.pop("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", None)
    a = scope / "A" / "中文, 100% & 🚀.txt"
    b = scope / "B" / "two.txt"
    c = scope / "A" / "three.txt"
    missing = scope / "A" / "deleted.txt"
    for f in (a, b, c):
        f.write_text(f.name, encoding="utf-8")

    def call(*args, error=None, data=None):
        token = uuid.uuid4().hex
        result = subprocess.run(
            [cli, *args, "--index-root", scope, "--json", "--no-dialog", "--request-id", token],
            input=data, cwd=scope, env=env, capture_output=True, timeout=12,
            creationflags=subprocess.CREATE_NO_WINDOW,
        )
        assert result.stdout.count(b"\n") == 1, result.stderr
        reply = json.loads(result.stdout.decode("utf-8"))
        assert reply["requestId"] == token
        assert reply["ok"] == (result.returncode == 0) == (error is None), reply
        assert reply.get("error") == error, reply
        return reply

    def nav(*args, **kwargs):
        return call(*args, "--wait-ready", **kwargs)

    def show(i):
        reply = nav("--select", a, "--reuse")
        assert reply["status"] == "ready" and reply["selection"] == [str(a)]
        return reply["hwnd"]

    def windows():
        return call("--list-windows")["windows"]

    try:
        assert Path(call("--capabilities")["executable"]) == app
        assert nav("--select", missing, error="not_found")["safeToRetry"]
        assert not windows()
        with concurrent.futures.ThreadPoolExecutor(4) as pool:
            handles = set(pool.map(show, range(6)))
        assert len(handles) == len(windows()) == 1
        hwnd = handles.pop()
        batch = [str(x) for x in [a, b, c, missing, a]]
        r = nav("--select", "--paths-file", "-", "--window", hwnd, "--skip-missing",
                data=json.dumps(batch).encode())
        assert r["partial"] and r["skipped"] == [str(missing)]
        tabs = call("--query", hwnd)["tabs"]
        assert len(tabs) == 2 and tabs == r["tabs"]
        assert set(tabs[0]["selection"]) == {str(a), str(c)}
        assert tabs[1]["ready"] and tabs[1]["selection"] == [str(b)]
        nav("--activate", "--window", hwnd, "--tab", tabs[1]["id"])
        assert call("--selection", "--window", hwnd)["selection"] == [str(b)]
        assert nav("--preview", b, "--reuse")["previewed"]
        assert nav("--select", missing, "--if-missing", "parent", "--reuse")["path"] == str(a.parent)
        split = nav("--new-window", "--split", "--select", a, b)
        assert split["hwnd"] != hwnd and len(windows()) == 2
        assert split["tabs"][0]["panes"]["right"]["selection"] == [str(b)]
        assert nav("--window", "0", "--open", scope, error="invalid_argument")["safeToRetry"]
        print("FileSkiff CLI smoke test passed")
    finally:
        # Only HWNDs discovered through this private executable, scope and
        # profile, and still belonging to the recorded PID, may receive WM_CLOSE.
        user = ctypes.WinDLL("user32")
        for window in windows():
            handle = ctypes.c_void_p(int(window["hwnd"]))
            pid = ctypes.c_ulong()
            user.GetWindowThreadProcessId(handle, ctypes.byref(pid))
            if pid.value == window["pid"]:
                user.PostMessageW(handle, 0x0010, 0, 0)
        deadline = time.monotonic() + 10
        while windows():
            if time.monotonic() >= deadline:
                raise TimeoutError("An isolated window is still open")
            time.sleep(0.05)


if __name__ == "__main__":
    if os.name != "nt" or not __debug__ or len(sys.argv) != 3:
        sys.exit("Use Python on Windows with assertions enabled and two EXE paths")
    work = Path(tempfile.mkdtemp(prefix="FileSkiff-cli-test-")).resolve()
    try:
        exercise(work, *(Path(v).resolve(strict=True) for v in sys.argv[1:]))
    finally:
        # Some WebView processes release their temporary profile after WM_CLOSE.
        deadline = time.monotonic() + 10
        if work.parent != Path(tempfile.gettempdir()).resolve() or not work.name.startswith("FileSkiff-cli-test-"):
            raise RuntimeError("Unexpected test directory")
        while work.exists():
            if work.resolve() != work:
                raise RuntimeError("Test path was redirected")
            try:
                shutil.rmtree(work)
            except OSError:
                if time.monotonic() >= deadline:
                    raise
                time.sleep(0.1)
