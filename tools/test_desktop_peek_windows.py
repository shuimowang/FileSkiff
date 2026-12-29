"""Test desktop Quick Look on a private, non-input Windows desktop (Python 3.10+).

Run with the path to a compiled FileSkiff.exe. The only input is directed
to identified windows of the isolated test job. Thread focus and relative
stacking can be tested here, but the interactive foreground cannot.
"""
import ctypes as c
from ctypes import wintypes as wt
from contextlib import ExitStack, contextmanager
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

if not __debug__:
    raise SystemExit("Run without -O or -OO.")
if sys.platform != "win32" or c.sizeof(c.c_void_p) != 8:
    raise SystemExit("Requires 64-bit Python on Windows.")


def check(ok, message):
    if not ok:
        raise RuntimeError(message)


def wait(read, label, timeout=5):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = read()
        if result:
            return result
        time.sleep(0.02)
    raise RuntimeError(f"Timed out waiting for {label}")


def api(lib, name, returns, *args):
    method = getattr(lib, name)
    method.restype, method.argtypes = returns, args
    return method


kernel = c.WinDLL("kernel32", use_last_error=True)
user = c.WinDLL("user32", use_last_error=True)
H, D, B, P, W = wt.HANDLE, wt.DWORD, wt.BOOL, c.c_void_p, wt.LPCWSTR
create_desktop = api(user, "CreateDesktopW", H, W, P, P, D, D, P)
close_desktop = api(user, "CloseDesktop", B, H)
set_desktop = api(user, "SetThreadDesktop", B, H)
thread_desktop = api(user, "GetThreadDesktop", H, D)
enum_proc = c.WINFUNCTYPE(B, H, wt.LPARAM)
enum_windows = api(user, "EnumDesktopWindows", B, H, enum_proc, wt.LPARAM)
window_thread = api(user, "GetWindowThreadProcessId", D, H, c.POINTER(D))
window_root = api(user, "GetAncestor", H, H, D)
find_child = api(user, "FindWindowExW", H, H, H, W, W)
is_visible = api(user, "IsWindowVisible", B, H)
is_minimized = api(user, "IsIconic", B, H)
show = api(user, "ShowWindowAsync", B, H, c.c_int)
place = api(user, "SetWindowPos", B, H, H, c.c_int, c.c_int, c.c_int, c.c_int, D)
post = api(user, "PostMessageW", B, H, wt.UINT, wt.WPARAM, wt.LPARAM)
create_job = api(kernel, "CreateJobObjectW", H, P, W)
assign_job = api(kernel, "AssignProcessToJobObject", B, H, H)
in_job = api(kernel, "IsProcessInJob", B, H, H, c.POINTER(B))
open_process = api(kernel, "OpenProcess", H, D, B, D)
image = api(kernel, "QueryFullProcessImageNameW", B, H, D, wt.LPWSTR, c.POINTER(D))
close = api(kernel, "CloseHandle", B, H)


class GuiThread(c.Structure):
    _fields_ = [
        ("size", D), ("flags", D), ("active", H), ("focus", H),
        ("capture", H), ("menu", H), ("move", H), ("caret", H), ("rect", wt.RECT),
    ]


class Startup(c.Structure):
    # Remaining STARTUPINFOW fields are zeroed on Win64.
    _fields_ = [("size", D), ("reserved", W), ("desktop", W), ("title", W), ("unused", c.c_char * 72)]


class Process(c.Structure):
    _fields_ = [("process", H), ("thread", H), ("pid", D), ("tid", D)]


def fixture(work, exe):
    scope = work / "Fixture"
    key = hashlib.sha256(str(scope).upper().encode()).hexdigest()[:24].upper()
    store = work / "Local" / "QingyuExplorer" / "Rust" / "Scopes" / key
    mapped = scope / "Mapped"
    for folder in [mapped, store / "Desktop", store / "PublicDesktop", work / "Roaming", work / "Temp"]:
        folder.mkdir(parents=True)
    paths = [store / "Desktop" / "Desktop.txt", mapped / "Mapped.txt"]
    for path in paths:
        path.write_text("FileSkiff preview test", encoding="utf8")
    settings = dict(active=0, tabs=[], favorites=[], prefs=dict(language="en", setupPending=False),
                    background=dict(owner=str(exe), desktop=True, winE=False, dialogs=False))
    group = "local-" + uuid.uuid4().hex
    board = dict(id="desk-" + uuid.uuid4().hex, ids=[group], selectedGroupId=group,
                 title="Board", board=dict(x=.25, y=.08, w=.63, h=.74, screen=0), opacity=.32)
    state = dict(format="FileSkiff.Desktop/1", revision=1, items=[], imported=None,
                 groups=[dict(id=group, title="Mapped", path=str(mapped))],
                 desktop=dict(hidden=False, layout=dict(windows=[board], view="large", groupOrder=[group])))
    for name, value in [("settings.json", settings), ("desktop.json", state)]:
        (store / name).write_text(json.dumps(value), encoding="utf8")
    return scope, store, paths


def start(stack, desktop, work, exe, scope, *, widgets=False, weather=False):
    job = create_job(None, None)
    check(job, "Cannot create an isolated process job")
    def cleanup():
        # Windows may release executable mappings just after CloseHandle.
        kernel.TerminateJobObject(H(job), 1)
        count = c.create_string_buffer(48)
        try:
            def empty():
                check(kernel.QueryInformationJobObject(H(job), 1, count, len(count), None),
                      "Cannot check remaining test processes")
                return D.from_buffer(count, 40).value == 0

            wait(empty, "test process cleanup")
        finally:
            close(job)

    stack.callback(cleanup)
    # JOBOBJECT_EXTENDED_LIMIT_INFORMATION on Win64, kill only members on last handle close.
    limits = c.create_string_buffer(144)
    D.from_buffer(limits, 16).value = 0x2000
    check(kernel.SetInformationJobObject(H(job), 9, limits, c.sizeof(limits)), "Cannot arm cleanup")
    env = {k: v for k, v in os.environ.items() if not k.upper().startswith("FILESKIFF_")}
    env.update(FILESKIFF_DESKTOP_QA="1", LOCALAPPDATA=str(work / "Local"),
               APPDATA=str(work / "Roaming"), TEMP=str(work / "Temp"), TMP=str(work / "Temp"))
    if widgets:
        env["FILESKIFF_WIDGET_QA"] = "1"
    if weather:
        env["FILESKIFF_WEATHER_QA"] = "online"
    block = c.create_unicode_buffer("\0".join(f"{k}={v}" for k, v in sorted(env.items())) + "\0")
    cmd = c.create_unicode_buffer(subprocess.list2cmdline([str(exe), "--standby", "--index-root", str(scope)]))
    si, pi = Startup(), Process()
    si.size, si.desktop = c.sizeof(si), desktop
    # Create suspended. No FileSkiff code runs before the job and desktop are assigned.
    flags = subprocess.CREATE_NO_WINDOW | 0x400 | 0x4
    check(kernel.CreateProcessW(str(exe), cmd, None, None, False, flags, block, str(work),
                                c.byref(si), c.byref(pi)), "Could not start isolated standby")
    stack.callback(close, pi.process)
    stack.callback(close, pi.thread)
    if not assign_job(job, pi.process):
        kernel.TerminateProcess(H(pi.process), 1)
        raise RuntimeError("Could not assign suspended test process to its job")
    check(kernel.ResumeThread(H(pi.thread)) == 1, "Could not resume test process")
    return job, pi


def identity(hwnd):
    pid = D()
    tid = window_thread(hwnd, c.byref(pid))
    return tid, pid.value


def class_name(hwnd):
    buf = c.create_unicode_buffer(128)
    user.GetClassNameW(H(hwnd), buf, len(buf))
    return buf.value


def gui(hwnd):
    state = GuiThread()
    state.size = c.sizeof(state)
    tid, _ = identity(hwnd)
    check(tid and user.GetGUIThreadInfo(tid, c.byref(state)), "Lost GUI thread")
    return state


class Desktop:
    def __init__(self, stack, work, exe, scope, store, *, widgets=False, weather=False):
        self.exe, self.store, self.counter = exe, store, 0
        name = "FileSkiffPeek-" + uuid.uuid4().hex
        thread = kernel.GetCurrentThreadId()
        original = thread_desktop(thread)
        self.desktop = create_desktop(name, None, None, 0, 0x1ff, None)
        check(original and self.desktop, "Cannot create private desktop")
        stack.callback(close_desktop, self.desktop)
        check(set_desktop(self.desktop), "Cannot join private desktop")
        stack.callback(set_desktop, original)
        check(thread_desktop(thread) != original, "Refusing the input desktop")
        check(user.SetThreadDpiAwarenessContext(P(-4)), "Per-monitor DPI context required")
        self.job, self.process = start(stack, name, work, exe, scope, widgets=widgets, weather=weather)
        self.standby = wait(lambda: next((h for h in self.windows()
                            if identity(h)[1] == self.process.pid and
                            class_name(h).startswith("FileSkiff.Standby.1.")), None), "standby")
        stack.callback(self.shutdown)
        self.parent = wait(lambda: next((h for h in self.windows()
                           if is_visible(h) and class_name(h).startswith("Window Class")), None),
                           "detached desktop", 15)
        self.canvas = wait(lambda: find_child(self.parent, None, "FileSkiff.Canvas.1", None), "canvas")
        self.verify(self.canvas)
        check(window_root(self.canvas, 2) == self.parent and identity(self.canvas) == identity(self.parent),
              "Unexpected canvas owner")
        wait(lambda: is_visible(self.canvas), "desktop rendering")

    def owns(self, hwnd):
        _, pid = identity(hwnd)
        proc = open_process(0x1000, False, pid) if pid else None
        if not proc:
            return False
        try:
            member, buf, length = B(), c.create_unicode_buffer(8192), D(8192)
            return (in_job(proc, self.job, c.byref(member)) and member.value
                    and image(proc, 0, buf, c.byref(length)) and Path(buf.value) == self.exe)
        finally:
            close(proc)

    def windows(self):
        result = []

        @enum_proc
        def collect(hwnd, _):
            result.append(hwnd)
            return 1

        # Before startup completes there may be no windows to enumerate.
        if not enum_windows(self.desktop, collect, 0):
            return []
        return [h for h in result if self.owns(h)]

    def verify(self, hwnd):
        check(self.owns(hwnd) and window_root(hwnd, 2) in self.windows(),
              "Refusing a window outside the private desktop or test job")

    def send(self, hwnd, message, key=0, point=0):
        self.verify(hwnd)
        check(post(hwnd, message, key, point), f"Failed message {message:#x} on {hwnd}")

    def shutdown(self):
        if self.standby in self.windows():
            self.send(self.standby, 0x10)
        check(kernel.WaitForSingleObject(H(self.process.process), 4500) == 0, "Standby failed to exit")

    def frame(self, hwnd=None):
        self.counter += 1
        path = self.store / f"desktop-frame-{self.counter}.json"
        check(not path.exists(), "Stale diagnostic frame")
        self.send(self.canvas if hwnd is None else hwnd, 0x8000 + 291, 0, self.counter)

        def read():
            try:
                return json.loads(path.read_bytes())
            except (OSError, ValueError):
                return None

        return wait(read, "desktop diagnostic frame")

    def select(self, key):
        hits = self.frame()["hits"]
        items = [r for r in hits if r["kind"] == "item" and r["id"] == key]
        check(len(items) == 1, "Expected one test item")
        r = items[0]
        x, y = r["x"] + r["w"] // 2, r["y"] + r["h"] // 2
        top = next((a for a in reversed(hits) if a["x"] <= x < a["x"] + a["w"]
                    and a["y"] <= y < a["y"] + a["h"]), None)
        check(top == r, "Fixture item is obscured")
        for message, keys in [(0x200, 0), (0x201, 1), (0x202, 0)]:
            self.send(self.canvas, message, keys, x | (y << 16))
        time.sleep(.15)
        check(self.frame()["selected"] == [key], "Selection failed")
        state = gui(self.canvas)
        check(state.active == self.parent and state.focus == self.canvas, "Canvas lacks focus")

    def previews(self):
        return [h for h in self.windows() if class_name(h) == "Zed::Window" and is_visible(h)]

    def exercise(self, path, defocus):
        key = "fs-" + hashlib.sha256(str(path).lower().encode()).hexdigest()
        self.select(key)
        self.send(self.canvas, 0x100, 32, 1)
        if defocus:
            # Hide only the test child to move focus to its parent before the
            # asynchronous preview starts. Never use global keyboard or mouse input.
            time.sleep(.04)
            self.verify(self.canvas)
            show(self.canvas, 0)
            wait(lambda: gui(self.canvas).focus == self.parent, "focus leaving canvas")
            check(not self.previews(), "Preview appeared before focus could move")
        hwnd = wait(lambda: next(iter(self.previews()), None), "preview window", 12)
        original = identity(hwnd)

        def above_source():
            order = self.windows()
            return hwnd in order and order.index(hwnd) < order.index(self.parent)

        def ready(label):
            def focused():
                state = gui(hwnd)
                return (not is_minimized(hwnd) and state.active == hwnd and
                        state.focus and window_root(state.focus, 2) == hwnd and above_source())

            wait(focused, label)
            check(self.previews() == [hwnd] and identity(hwnd) == original, "Duplicate or replaced preview")
            check(not user.GetWindowLongW(H(hwnd), -20) & 8, "Preview is permanently topmost")

        if defocus:
            for _ in range(20):
                state = gui(hwnd)
                check(not state.active and not state.focus, "Preview took focus after source lost it")
                time.sleep(.02)
            self.verify(self.canvas)
            show(self.canvas, 4)
            wait(lambda: is_visible(self.canvas), "canvas restored")
            self.select(key)
        else:
            ready("initial preview focus")
            time.sleep(.25)
        self.verify(hwnd)
        self.verify(self.parent)
        check(place(hwnd, self.parent, 0, 0, 0, 0, 0x213), "Could not put preview behind host")
        wait(lambda: not above_source(), "test occlusion")
        self.send(self.canvas, 0x100, 32, 1)
        ready("raising occluded preview")
        self.verify(hwnd)
        show(hwnd, 6)
        wait(lambda: is_minimized(hwnd), "minimizing preview")
        self.send(self.canvas, 0x100, 32, 1)
        ready("restoring minimized preview")
        self.send(hwnd, 0x100, 27, 0x10001)
        wait(lambda: hwnd not in self.windows(), "Escape close")
        time.sleep(.2)
        check(not self.previews() and self.frame()["selected"] == [key], "Lost selection on close")
        print(f"{path.stem} ({'focus moved' if defocus else 'normal'}) passed")


@contextmanager
def workspace():
    temp = tempfile.TemporaryDirectory(prefix="fileskiff-peek-")
    try:
        yield Path(temp.name).resolve()
    finally:
        # A just-exited process can briefly retain an image mapping even
        # after the job reports zero active processes. Preserve the test error.
        for attempt in range(40):
            try:
                temp.cleanup()
                break
            except PermissionError:
                if attempt == 39:
                    raise
                time.sleep(.05)


def main():
    if len(sys.argv) != 2:
        raise SystemExit("Usage: python test_desktop_peek_windows.py <FileSkiff.exe>")
    source = Path(sys.argv[1]).resolve(strict=True)
    check(source.is_file() and source.suffix.lower() == ".exe", "Expected a compiled FileSkiff.exe")
    with workspace() as work:
        exe = work / "FileSkiff.exe"
        shutil.copyfile(source, exe)
        scope, store, paths = fixture(work, exe)
        with ExitStack() as stack:
            desktop = Desktop(stack, work, exe, scope, store)
            for defocus in (False, True):
                for path in paths:
                    try:
                        desktop.exercise(path, defocus)
                    except Exception as error:
                        raise RuntimeError(f"{path.stem} (focus moved={defocus}): {error}") from error
    print("FileSkiff desktop Quick Look passed")


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        sys.exit(f"Desktop preview test failed: {error}")
