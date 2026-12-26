"""Windows GPUI navigation regression tests, Python 3.10+, no extra packages.

Run python -B tools/test_navigation_windows.py <path-to-FileSkiff.exe>.
Uses a fresh test process, scoped index and generated folders. No global input,
registration changes, clipboard writes or interaction with existing windows.
"""
import ctypes
from ctypes import wintypes as wt
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import time


def run(executable: Path, work: Path):
    app = work / "FileSkiff.exe"
    shutil.copyfile(executable, app)
    root = work / "Samples"
    names = ["00", "Alpha", "Amber", "Atlas", "Bravo"]
    for name in names:
        (root / name).mkdir(parents=True)
    deep = root / "Alpha" / "Deep"
    deep.mkdir()
    for n in range(60):
        (root / f"Item{n:02d}").mkdir()

    env = {k: v for k, v in os.environ.items() if not k.upper().startswith("FILESKIFF_")}
    for key in ("LOCALAPPDATA", "APPDATA", "USERPROFILE", "TEMP", "TMP"):
        path = work / key
        path.mkdir()
        env[key] = str(path)
    scope = hashlib.sha256(str(root).upper().encode()).hexdigest()[:24].upper()
    profile = work / "LOCALAPPDATA" / "QingyuExplorer" / "Rust" / "Scopes" / scope
    profile.mkdir(parents=True)
    prefs = dict(restoreTabs=False, setupPending=False, language="en", showTips=False,
                 showHidden=False, shortcuts={"main:Alt+↑": "F1"})
    (profile / "settings.json").write_text(
        json.dumps(dict(prefs=prefs, tabs=[], favorites=[], active=0)), encoding="utf-8"
    )
    user = ctypes.WinDLL("user32", use_last_error=True)
    user.GetWindowThreadProcessId.argtypes = [wt.HWND, ctypes.POINTER(wt.DWORD)]
    user.PostMessageW.argtypes = [wt.HWND, wt.UINT, wt.WPARAM, wt.LPARAM]
    user.GetClientRect.argtypes = [wt.HWND, ctypes.POINTER(wt.RECT)]
    common = dict(env=env, cwd=work, stdin=subprocess.DEVNULL, creationflags=subprocess.CREATE_NO_WINDOW)
    args = ["--index-root", str(root)]
    hwnd = None

    def call(*command):
        reply = subprocess.run(
            [app, *command, *args, "--json", "--no-dialog", "--timeout-ms", "2500"],
            timeout=5, capture_output=True, **common
        )
        return json.loads(reply.stdout)

    def owned():
        pid = wt.DWORD()
        return (hwnd is not None and proc.poll() is None
                and user.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
                and pid.value == proc.pid)

    def post(msg, key=0, data=0):
        if not owned() or not user.PostMessageW(hwnd, msg, key, data):
            raise RuntimeError("Test window no longer available")

    def key(vk):
        if any(user.GetAsyncKeyState(k) & 0x8000 for k in (16, 17, 18, 91, 92)):
            raise RuntimeError("Release keyboard modifiers before testing")
        bits = 1 | user.MapVirtualKeyW(vk, 0) << 16
        if vk in (0x23, 0x24, 0x28):
            bits |= 1 << 24
        post(0x100, vk, bits)
        post(0x101, vk, bits | 0xC0000000)

    def side(button):
        rect = wt.RECT()
        if not owned() or not user.GetClientRect(hwnd, ctypes.byref(rect)):
            raise RuntimeError("Cannot read test client area")
        point = (rect.right // 2) | (rect.bottom // 2) << 16
        post(0x200, 0, point)
        post(0x20B, (button << 16) | (32 if button == 1 else 64), point)
        post(0x20C, button << 16, point)

    def address(text):
        key(0x73)  # F4
        for (unit,) in struct.iter_unpack("<H", text.encode("utf-16le")):
            post(0x102, unit, 1)
        key(0x0D)

    def expect(directory, selected=None):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            state = call("--query", str(hwnd))
            if state.get("ok") and state.get("ready") and state.get("pid") == proc.pid:
                if Path(state["path"]) == directory and (
                    selected is None or [Path(p) for p in state["selection"]] == [directory / selected]
                ):
                    print(directory.relative_to(root), selected or "")
                    return
            time.sleep(0.06)
        raise AssertionError((directory, selected, state.get("path"), state.get("selection")))

    def wait_window():
        nonlocal hwnd
        hwnd = None
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline and proc.poll() is None:
            windows = call("--list-windows").get("windows", [])
            hwnd = next((int(w["hwnd"]) for w in windows if w["pid"] == proc.pid), None)
            if owned():
                break
            time.sleep(0.12)
        if not owned():
            raise RuntimeError("No matching test window")

    proc = subprocess.Popen([app, "--open", str(root), *args], **common)
    try:
        wait_window()
        expect(root)
        key(0x24)
        expect(root, "00")
        key(ord("A"))
        key(ord("M"))
        expect(root, "Amber")
        key(0x24)
        expect(root, "00")
        for name in ["Alpha", "Amber", "Atlas", "Alpha"]:
            key(ord("A"))
            expect(root, name)
        key(0x0D)
        expect(root / "Alpha")
        key(0x24)
        expect(root / "Alpha", "Deep")
        key(0x0D)
        expect(deep)
        side(1)
        expect(root / "Alpha", "Deep")
        key(8)
        expect(root, "Alpha")
        side(2)
        expect(root / "Alpha", "Deep")
        side(2)
        expect(deep)
        # Invalid typed paths must not commit a visit or clear the selection.
        key(8)
        expect(root / "Alpha", "Deep")
        sample = root / "Bravo" / "A, 中文 2.txt"
        sample.write_text("address fixture", encoding="utf-8")
        address("no such folder")
        time.sleep(0.25)
        expect(root / "Alpha", "Deep")
        key(0x1B)
        address(f'"{sample}"')
        expect(sample.parent, sample.name)
        key(8)
        expect(root / "Alpha", "Deep")
        address(r"..\Bravo")
        expect(sample.parent)
        print("Address errors, file reveal and history passed")

        # Explicitly hide the fixture, then use Up. The parent must include
        # just this item even though the user preference remains unchanged.
        mark = ctypes.windll.kernel32.SetFileAttributesW
        mark.argtypes = [wt.LPCWSTR, wt.DWORD]
        mark.restype = wt.BOOL
        assert sample.parent.resolve().is_relative_to(work)
        assert mark(str(sample.parent), 2)
        key(0x70)
        expect(root, "Bravo")
        side(1)
        expect(sample.parent)
        side(2)
        expect(root, "Bravo")
        assert mark(str(sample.parent), 0x80)
        print("Explicit hidden selection on Up and Forward passed")
    finally:
        if owned():
            post(0x10)
        proc.wait(timeout=10)
    if proc.returncode:
        raise RuntimeError(f"Test process exited with {proc.returncode}")

    # A new process using the generated profile only. The active split
    # must be ready without enumerating the other saved tabs.
    def side_state(path):
        return dict(path=str(path), sort="type", descending=True, viewMode="list")

    def tab(left, right=None):
        return dict(left=side_state(left), right=side_state(right or left),
                    split=right is not None, active="right" if right else "left")

    sample = root / "Atlas" / "中文 01.txt"
    sample.write_text("fixture", encoding="utf-8")
    tabs = [tab(root / "00", root / "Amber"), tab(root / "Alpha", deep), tab(sample.parent)]
    prefs["restoreTabs"] = True
    settings = profile / "settings.json"
    if not settings.resolve().is_relative_to(work) or settings.is_symlink():
        raise RuntimeError("Unexpected test settings path")
    settings.write_text(json.dumps(dict(prefs=prefs, tabs=tabs, favorites=[], active=1)), encoding="utf-8")
    proc = subprocess.Popen([app, *args], **common)
    try:
        wait_window()
        expect(deep)

        def wait_split(index):
            deadline = time.monotonic() + 6
            while time.monotonic() < deadline:
                state = call("--query", str(hwnd))
                if state.get("activeTab") == index and state.get("activePane") == "right":
                    sides = state["tabs"][index]["panes"]
                    if sides["left"]["ready"] and sides["right"]["ready"]:
                        return state["tabs"]
                time.sleep(0.05)
            raise AssertionError("Restored split did not finish loading")

        restored = wait_split(1)
        assert len(restored) == 3
        for index in (0, 2):
            pane = restored[index]["panes"]["left"]
            assert pane["deferred"] and not pane["ready"]
        receipt = call("--activate", "--window", str(hwnd), "--tab", restored[0]["id"], "--wait-ready")
        assert receipt["ok"] and receipt["ready"], receipt
        assert wait_split(0)[2]["panes"]["left"]["deferred"]
        request = call("--select", str(sample), "--tab", restored[2]["id"], "--window",
                       str(hwnd), "--background", "--wait-ready")
        assert request["ok"], request
        loaded = wait_split(0)
        assert loaded[2]["id"] == restored[2]["id"]
        assert loaded[2]["selection"] == [str(sample)]
        assert loaded[2]["ready"] and not loaded[2]["panes"]["left"].get("deferred")
    finally:
        if owned():
            post(0x10)
        proc.wait(timeout=10)
    assert proc.returncode == 0
    saved = json.loads(settings.read_text(encoding="utf-8-sig"))
    assert saved["active"] == 0 and len(saved["tabs"]) == 3
    assert saved["tabs"][1]["right"]["viewMode"] == "list"
    print("Deferred restore, split activation and background selection passed")


if __name__ == "__main__":
    if sys.platform != "win32" or len(sys.argv) != 2 or not __debug__:
        raise SystemExit(__doc__)
    source = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="FileSkiff-navigation-") as tmp:
        run(source, Path(tmp).resolve())
    print("GPUI navigation passed")
