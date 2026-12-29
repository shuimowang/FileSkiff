"""Run python -B tools/test_desktop_summon_windows.py <FileSkiff.exe>.

Exercise real registrations and UI dispatch on a private Windows desktop.
No SendInput or user's global shortcut. A physical OLE drop still needs a
separate interactive integration test.
"""
import ctypes as c
import json
import shutil
import sys
import time
import uuid
from contextlib import ExitStack
from pathlib import Path

import test_desktop_peek_windows as qa
from test_desktop_widgets_windows import center, hit, key

window_long = qa.api(qa.user, "GetWindowLongPtrW", c.c_ssize_t, qa.H, c.c_int)
get_prop = qa.api(qa.user, "GetPropW", qa.H, qa.H, qa.W)
F23, F24 = (0x86 << 16) | 7, (0x87 << 16) | 7
SHORTCUT = "Ctrl+Alt+Shift+F23"


class Session(qa.Desktop):
    def controller(self):
        handle = window_long(self.canvas, -21)
        self.verify(handle)
        return handle

    def status(self):
        return get_prop(self.controller(), "FileSkiff.WidgetShortcut.1")

    def toggle(self, detail=F23):
        self.send(self.controller(), 0x312, 0x4853, detail)

    def popup(self):
        visible = [h for h in self.windows() if qa.class_name(h) == "FileSkiff.WidgetPopup.1"
                   and qa.is_visible(h)]
        assert len(visible) <= 1
        return visible[0] if visible else None

    def opened(self):
        h = qa.wait(self.popup, "show widget popup")
        assert window_long(h, -20) & (8 | 128) == 8 | 128  # topmost, no taskbar button
        assert qa.identity(h) == qa.identity(self.canvas)
        return h

    def closed(self, h):
        qa.wait(lambda: h not in self.windows(), "destroy temporary window")
        assert not self.popup()

    def cancel_drag(self, sample):
        # Test a drag which loses capture before the file payload is ready.
        # Never fake a physical button state to start a real Windows drop.
        self.toggle()
        h = self.opened()
        f = self.frame(h)
        source = hit(f, "item", id=key(sample))
        x, y = center(source)
        self.send(h, 0x201, 1, x | (y << 16))
        self.send(h, 0x8000 + 357, 0x200 | (8 << 16), (x+60) | (y << 16))
        self.until(h, lambda frame: frame["selected"] == [key(sample)])
        self.press(h, 27)
        self.closed(h)
        assert sample.is_file()

    def press(self, h, k, mods=0):
        self.send(h, 0x8000 + 357, 0x100 | (mods << 16), k)

    def click_at(self, h, row):
        x, y = center(row)
        self.send(h, 0x201, 1, x | (y << 16))
        self.send(h, 0x202, 0, x | (y << 16))

    def until(self, h, condition):
        def sample():
            time.sleep(.075)
            f = self.frame(h)
            return f if condition(f) else None
        return qa.wait(sample, "widget frame", 10)


def scenario(source, mode):
    with qa.workspace() as root:
        exe = root / "FileSkiff.exe"
        shutil.copyfile(source, exe)
        scope, store, paths = qa.fixture(root, exe)
        config = store / "desktop.json"
        data = json.loads(config.read_bytes())
        layout = data["desktop"]["layout"]
        data["desktop"]["hidden"] = mode == "hidden"
        board = layout["windows"][0]
        layout["widgetShortcut"] = SHORTCUT
        sample = scope / "资料 1" / "日本語.txt"
        sample.parent.mkdir()
        sample.write_bytes(b"test")
        group = "local-" + uuid.uuid4().hex
        if mode == "empty":
            layout["windows"] = []
        elif mode == "pin":
            for i in range(44):
                (scope / f"hit-{i:03d}.txt").write_bytes(b"pin")
            rule = dict(query="hit-", filters=dict(extensions=["txt"]), order="name")
            data["groups"][0].update(path="", title="Saved", search=dict(request=rule, relative=0))
            board["view"] = "list"
        else:
            data["groups"].append(dict(id=group, path=str(sample.parent), title="Docs"))
            board.update(autoFold=True)
            if mode == "two":
                layout["windows"].insert(0, dict(id="desk-" + uuid.uuid4().hex,
                    title="Docs", ids=[group], selectedGroupId=group,
                    board=dict(x=.01, y=.01, w=.42, h=.5)))
            else:
                board["ids"].append(group)
        config.write_text(json.dumps(data), encoding="utf8")
        original = config.read_bytes()
        with ExitStack() as stack:
            q = Session(stack, root, exe, scope, store, widgets=True)
            qa.wait(lambda: q.status() == F23, "register scoped hotkey")
            if mode == "pin":
                q.until(q.canvas, lambda f: f["pins"] and f["pins"][0]["count"] == 44)
            if mode == "normal":
                q.select(key(paths[0]))
            before = q.frame()
            q.toggle(F24)
            time.sleep(.14)
            assert not q.popup()
            q.toggle()
            h = q.opened()
            f = q.frame(h)
            assert f["temporary"] and f["desktopItems"] == 0 and not f["selected"]
            assert not [r for r in f["hits"] if r["kind"] == "item" and not r["window"]]
            assert not any(r.get("tool") in {"add", "fold", "settings", "more"} for r in f["hits"])
            if mode == "empty":
                assert not f["boardItems"]
                q.click_at(h, hit(f, "tool", tool="close"))
            elif mode == "pin":
                assert 1 < f["boardItems"] < 44
                q.press(h, 65, 1)
                q.until(h, lambda frame: len(frame["selected"]) == 44)
                q.press(h, 27)
            else:
                assert hit(f, "item")["id"] == key(paths[1])
                q.click_at(h, hit(f, "item"))
                q.until(h, lambda frame: frame["selected"] == [key(paths[1])])
                if mode == "two":
                    q.click_at(h, hit(f, "tool", tool="next-widget"))
                else:
                    q.click_at(h, hit(f, "tab", group=group))
                f = q.until(h, lambda frame: any(r["kind"] == "item" and r["group"] == group
                                                for r in frame["hits"]))
                assert not f["selected"]
                q.click_at(h, hit(f, "item", id=key(sample)))
                q.until(h, lambda frame: frame["selected"] == [key(sample)])
                for k in (46, 113):  # Delete, F2
                    q.press(h, k)
                assert sample.read_bytes() == b"test"
                q.press(h, 27)
            q.closed(h)
            after = q.frame()
            for name in ("hidden", "windows", "selected", "revision"):
                assert after[name] == before[name], (name, after[name], before[name])
            if mode == "normal":
                contents = paths[1].read_bytes()
                q.cancel_drag(paths[1])
                assert paths[1].read_bytes() == contents
                assert q.frame()["selected"] == before["selected"]
                q.toggle()
                h = q.opened()
                # On a non-input desktop explicitly dispatch WA_INACTIVE for
                # an owned target. No foreground API is called by the harness.
                q.send(h, 6, 0, q.parent)
                q.closed(h)
                assert q.frame()["selected"] == before["selected"]
                print("Esc with capture and deactivation preserve selection and files")
            for _ in range(3):
                q.toggle()
                h = q.opened()
                q.toggle()
                q.closed(h)
            assert config.read_bytes() == original
            if mode == "normal":
                data["revision"] += 1
                layout["widgetShortcut"] = "Ctrl+Alt+Shift+F24"
                config.write_text(json.dumps(data), encoding="utf8")
                qa.wait(lambda: q.status() == F24, "changed binding")
                q.toggle()
                time.sleep(.18)
                assert not q.popup()
                q.toggle(F24)
                h = q.opened()
                data["revision"] += 1
                layout["widgetShortcut"] = ""
                config.write_text(json.dumps(data), encoding="utf8")
                qa.wait(lambda: q.status() is None, "release hotkey")
                q.closed(h)
        print(f"{mode}: widget shortcut, dismissal and desktop isolation passed")


if __name__ == "__main__":
    if sys.platform != "win32" or not __debug__ or len(sys.argv) != 2:
        raise SystemExit(__doc__)
    program = Path(sys.argv[1]).resolve(strict=True)
    qa.check(program.is_file() and program.suffix.lower() == ".exe", "Expected FileSkiff.exe")
    for variant in ("normal", "two", "hidden", "empty", "pin"):
        scenario(program, variant)
