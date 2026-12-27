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


def check_help(cli: Path, app: Path, profile: Path, env):
    """Use a real console alias and GUI EXE, without changing desktop settings."""
    settings = profile / "QingyuExplorer" / "Rust" / "settings.json"
    settings.parent.mkdir(parents=True)

    def run(program, *arguments, status=0):
        proc = subprocess.run(
            [program, *arguments], cwd=profile, env=env, capture_output=True,
            timeout=8, creationflags=subprocess.CREATE_NO_WINDOW,
        )
        assert proc.returncode == status, (proc.returncode, arguments, proc.stderr)
        assert not proc.stderr, proc.stderr
        return proc.stdout.decode("utf-8").rstrip("\r\n")

    # A fresh profile and an explicit "follow Windows" preference should
    # produce the same resolved locale. Help must not persist that locale.
    default = json.loads(run(cli, "--help", "--json"))
    assert default["language"] in {"en", "zh-CN", "zh-TW", "ja", "ko"}
    assert not settings.exists()
    state = {"active": 0, "tabs": [], "favorites": [], "prefs": {}}
    for language, heading in [
        ("en", "Usage"), ("zh-TW", "用法"), ("ja", "使い方"),
        ("ko", "사용법"), ("zh-CN", "用法"),
    ]:
        state["prefs"]["language"] = language
        saved = json.dumps(state).encode()
        settings.write_bytes(saved)
        overview = run(cli, "--help")
        assert heading in overview and overview.count("FileSkiff 2.") == 1, overview
        assert "--query active" in overview and "--active-window" in overview
        assert run(app, "-h") == overview
        for topic in (None, "select", "reuse", "query", "active-window"):
            args = ["--help"] if topic is None else ["--help", topic]
            raw = run(cli, *args, "--json", "--request-id", "help-test")
            assert "\n" not in raw
            page = json.loads(raw)
            assert page["ok"] and page["requestId"] == "help-test"
            assert page["language"] == language and page["topic"] == topic
            assert page["help"] == (overview if not topic else run(cli, "--help", "--" + topic))
        assert settings.read_bytes() == saved
    state["prefs"]["language"] = "system"
    saved = json.dumps(state).encode()
    settings.write_bytes(saved)
    followed = json.loads(run(cli, "--help", "--json"))
    assert followed["language"] == default["language"]
    assert followed["help"] == default["help"]
    assert settings.read_bytes() == saved
    assert run(cli, "/?", "select") == run(cli, "--help=select")
    failure = json.loads(run(cli, "--help", "not-a-command", "--json", status=2))
    assert failure["error"] == "invalid_argument"
    print("Localized help and JSON passed")


def close_test_resident(app: Path):
    # A successful GUI close now leaves a tray owner behind. Match its full
    # executable path before requesting normal shutdown of that process.
    from ctypes import wintypes as wt

    user, kernel = ctypes.WinDLL("user32"), ctypes.WinDLL("kernel32")
    kernel.OpenProcess.restype = wt.HANDLE
    kernel.CloseHandle.argtypes = [wt.HANDLE]
    kernel.QueryFullProcessImageNameW.argtypes = [wt.HANDLE, wt.DWORD, wt.LPWSTR, ctypes.POINTER(wt.DWORD)]
    closed = []

    @ctypes.WINFUNCTYPE(wt.BOOL, wt.HWND, wt.LPARAM)
    def probe(hwnd, unused):
        cls = ctypes.create_unicode_buffer(128)
        user.GetClassNameW(wt.HWND(hwnd), cls, len(cls))
        if not cls.value.startswith("FileSkiff.Standby.1."):
            return True
        pid = wt.DWORD()
        user.GetWindowThreadProcessId(wt.HWND(hwnd), ctypes.byref(pid))
        handle = kernel.OpenProcess(0x1000, False, pid.value)
        if handle:
            try:
                image = ctypes.create_unicode_buffer(32768)
                length = wt.DWORD(len(image))
                if kernel.QueryFullProcessImageNameW(handle, 0, image, ctypes.byref(length)) and Path(image.value) == app:
                    closed.append(user.PostMessageW(wt.HWND(hwnd), 0x0010, 0, 0))
            finally:
                kernel.CloseHandle(handle)
        return True

    assert user.EnumWindows(probe, 0)
    assert all(closed)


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
        check_help(cli, app, profile, env)
        assert Path(call("--capabilities")["executable"]) == app
        assert nav("--select", missing, error="not_found")["safeToRetry"]
        assert not windows()
        with concurrent.futures.ThreadPoolExecutor(4) as pool:
            handles = set(pool.map(show, range(6)))
        assert len(handles) == len(windows()) == 1
        hwnd = handles.pop()
        # Windows may still report the last foreground HWND momentarily.
        # Minimized FileSkiff remains eligible only for --query active.
        user = ctypes.WinDLL("user32")
        handle = ctypes.c_void_p(int(hwnd))
        user.ShowWindow(handle, 6)  # SW_MINIMIZE
        assert user.IsIconic(handle)
        minimized = call("--query", "active")
        assert minimized["hwnd"] == hwnd and minimized["minimized"] and not minimized["foreground"]
        call("--active-window", error="window_not_found")
        nav("--activate", "--window", hwnd)
        assert not user.IsIconic(handle)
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
        # One oversized group must not displace two small background selections.
        extra = scope / "Large"
        extra.mkdir()
        paths = [extra / (f"{i:04d}-" + "清单" * 55 + ".txt") for i in range(3100)]
        for path in paths:
            path.touch()
        data = json.dumps(list(map(str, paths)), ensure_ascii=False).encode()
        assert len(data) > 1024 * 1024
        target = split["hwnd"]
        over = nav("--select", "--paths-file", "-", "--window", target, "--new-tab",
                   "--timeout-ms", "10000", data=data, error="too_large")
        assert not over["safeToRetry"]
        status = call("--query", target)
        assert status["truncated"] and status["selectionCount"] == len(paths)
        assert status["selection"] == []
        old = status["tabs"][0]["panes"]
        for side, file in (("left", a), ("right", b)):
            assert not old[side]["truncated"] and old[side]["selection"] == [str(file)]
        call("--selection", "--window", target, error="too_large")
        for path in paths[:2]:
            result = nav("--select", path, "--window", target, "--reuse")
            assert result["selection"] == [str(path)] and not result["truncated"]
            assert call("--selection", "--window", target)["selection"] == [str(path)]
        print("Oversized foreground selection preserved both background panes")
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
        close_test_resident(app)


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
