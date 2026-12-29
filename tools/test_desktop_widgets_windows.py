"""Desktop widgets, on a private, non-input Windows desktop.

Run python -B tools/test_desktop_widgets_windows.py <FileSkiff.exe>.
Only the scoped test executable, sample paths and its own validated HWNDs are
used. Does not move the physical pointer, start third-party programs, register
a shell handler, change user preferences or attach to the real Explorer.
"""

from contextlib import ExitStack
from pathlib import Path
import hashlib
import json
import shutil
import sys
import time
import uuid

import test_desktop_peek_windows as qa


def key(path):
    return "fs-" + hashlib.sha256(str(path).lower().encode()).hexdigest()


def hit(frame, kind, **matches):
    return next(h for h in frame["hits"]
                if h["kind"] == kind and all(h.get(k) == v for k, v in matches.items()))


def center(row):
    return row["x"] + row["w"] // 2, row["y"] + row["h"] // 2


class WidgetDesktop(qa.Desktop):
    def wait_frame(self, condition, label, timeout=10):
        def sample():
            # The canvas writes a diagnostic image only on request.
            time.sleep(.09)
            frame = self.frame()
            return frame if condition(frame) else None
        return qa.wait(sample, label, timeout)

    def point(self, row, held=False):
        # A non-input desktop has no hardware cursor. Emulate the native
        # canvas's forwarded client move (TrackMouseEvent would report LEAVE
        # immediately), leaving click and key routing in the actual window.
        x, y = center(row)
        self.send(self.canvas, 0x8000 + 357, 0x200 | ((8 if held else 0) << 16), x | (y << 16))

    def click(self, row):
        x, y = center(row)
        self.point(row)
        self.send(self.canvas, 0x201, 1, x | (y << 16))
        self.send(self.canvas, 0x202, 0, x | (y << 16))

    def leave(self):
        self.send(self.canvas, 0x2A3)

    def escape(self):
        self.send(self.canvas, 0x100, 27, 1)

    def popup(self, depth):
        return self.wait_frame(lambda f: f["depth"] == depth
                               and f["hits"][-1]["kind"] == "child", f"hover level {depth}")

    def check_item_tip(self, item, suffix):
        before = self.frame()
        self.point(item)
        shown = self.wait_frame(lambda f: f["tooltip"], "file hover")
        tip = shown["tooltip"]
        assert tip["name"].endswith(suffix) and len(tip["rows"]) >= 2
        x, y = center(item)
        assert not (tip["x"] <= x < tip["x"]+tip["w"] and tip["y"] <= y < tip["y"]+tip["h"])
        assert shown["selected"] == before["selected"]
        assert shown["revision"] == before["revision"]
        self.leave()
        self.wait_frame(lambda f: f["tooltip"] is None, "dismiss item tip")


def folders(desktop, source, branch, incoming):
    widget = lambda f: f["windows"][0]
    first = desktop.frame()
    assert not widget(first)["folded"] and not widget(first)["new"]
    desktop.check_item_tip(hit(first, "item", id=key(source)), source.name)
    desktop.click(hit(first, "tool", tool="fold"))
    desktop.leave()
    rolled = desktop.wait_frame(lambda f: widget(f)["folded"], "fold")
    header = hit(rolled, "header")
    assert widget(rolled)["h"] == header["h"]
    assert all(h["kind"] in {"header", "tool", "body"}
               for h in rolled["hits"] if h["window"])
    desktop.point(header)
    opened = desktop.wait_frame(lambda f: not widget(f)["folded"], "reveal")
    assert widget(opened)["h"] == widget(first)["h"]
    desktop.leave()
    desktop.wait_frame(lambda f: widget(f)["folded"], "leave")
    partial = incoming / "item.crdownload"
    partial.write_bytes(b"initial")
    desktop.wait_frame(lambda f: widget(f)["downloading"] == 1 and widget(f)["new"] == 0,
                       "download in progress")
    partial.rename(incoming / "item.txt")
    marked = desktop.wait_frame(lambda f: widget(f)["new"] == 1, "arrival on inactive tab")
    assert widget(marked)["folded"] and widget(marked)["downloading"] == 0
    desktop.point(hit(marked, "header"))
    board = desktop.wait_frame(lambda f: not widget(f)["folded"], "reveal with new item")
    folder = hit(board, "item", id=key(branch))
    desktop.point(folder)
    level = desktop.popup(1)
    (incoming / "independent.txt").write_text("another tab", encoding="utf8")
    time.sleep(.55)
    hovering = desktop.frame()
    assert hovering["depth"] == 1 and hovering["tooltip"] is None
    desktop.point(hit(level, "child"))
    desktop.popup(2)
    desktop.escape()
    desktop.wait_frame(lambda f: f["depth"] == 0, "dismiss")
    dest = branch / "child" / source.name
    for cancel in (True, False):
        print("Testing", "cancel" if cancel else "drop", flush=True)
        start = hit(desktop.frame(), "item", id=key(source))
        x, y = center(start)
        desktop.point(start)
        desktop.send(desktop.canvas, 0x201, 1, x | (y << 16))
        # Down goes through the canvas window procedure; do not let a
        # forwarded move overtake the queued native press.
        desktop.wait_frame(lambda f: f["selected"] == [key(source)], "drag selection")
        desktop.point(folder, held=True)
        level = desktop.popup(1)
        child = hit(level, "child")
        desktop.point(child, held=True)
        active = desktop.popup(2)
        target = [h for h in active["hits"] if h["kind"] == "flyout"][-1]
        x, y = target["x"] + 25, target["y"] + 14
        if cancel:
            desktop.escape()
            desktop.wait_frame(lambda f: f["depth"] == 0, "cancel before release")
        desktop.send(desktop.canvas, 0x202, 8, x | (y << 16))  # Ctrl = copy
        desktop.wait_frame(lambda f: f["depth"] == 0, "finish drag")
        if cancel:
            assert not dest.exists()
        else:
            qa.wait(lambda: dest.is_file() and dest.read_bytes() == source.read_bytes(),
                    "copy into nested folder")
        assert source.is_file()
        desktop.leave()
        desktop.wait_frame(lambda f: widget(f)["folded"], "collapse after drag")
        desktop.point(header)
        desktop.wait_frame(lambda f: not widget(f)["folded"], "reveal after drag")
    print("Fold, unread arrivals, unrelated writes, cascade, Esc and nested drop passed")


def live_search(desktop, scope, store):
    def ready(n):
        return desktop.wait_frame(lambda f: f["pins"] and f["pins"][0]["loaded"]
                                  and f["pins"][0]["count"] == n, f"{n} pinned matches", 18)

    first = ready(500)
    assert first["pins"][0]["more"]
    desktop.check_item_tip(next(item for item in first["hits"]
                                if item["kind"] == "item" and item["window"]), ".png")
    desktop.click(hit(first, "tool", tool="next-page"))
    page = ready(3)
    assert not page["pins"][0]["more"]
    changed = scope / "example-503.png"
    changed.write_bytes(b"sample")
    ready(4)
    moved = changed.rename(changed.with_suffix(".txt"))
    page = ready(3)
    desktop.click(hit(page, "tool", tool="prev-page"))
    ready(500)
    original = json.loads((store / "desktop.json").read_bytes())
    assert not any("items" in g for g in original["groups"])
    assert moved.read_bytes() == b"sample"
    print("Bounded results, page navigation and live filter updates passed")


def exercise(source, pin):
    with qa.workspace() as root:
        exe = root / "FileSkiff.exe"
        shutil.copyfile(source, exe)
        scope, store, paths = qa.fixture(root, exe)
        model = store / "desktop.json"
        data = json.loads(model.read_bytes())
        board = data["desktop"]["layout"]["windows"][0]
        if not pin:
            branch = scope / "Mapped" / "Project"
            (branch / "child").mkdir(parents=True)
            (branch / "child" / "example.txt").write_bytes(b"test")
            inbox = scope / "Incoming"
            inbox.mkdir()
            other = "local-" + uuid.uuid4().hex
            data["groups"].append(dict(id=other, path=str(inbox), title="Incoming"))
            board["ids"].append(other)
        else:
            for i in range(503):
                (scope / f"example-{i:03d}.png").write_bytes(b"sample")
            rule = dict(query="example-", filters=dict(extensions=["png"]), order="name")
            data["groups"][0].update(path="", title="Saved", search=dict(request=rule, relative=0))
            board["view"] = "list"
        model.write_text(json.dumps(data), encoding="utf8")
        with ExitStack() as stack:
            session = WidgetDesktop(stack, root, exe, scope, store)
            if pin:
                live_search(session, scope, store)
            else:
                folders(session, paths[1], branch, inbox)
        if not pin:
            saved = json.loads(model.read_bytes())["desktop"]["layout"]
            assert saved["windows"][0]["autoFold"] and not saved.get("directories")


if __name__ == "__main__":
    if sys.platform != "win32" or not __debug__ or len(sys.argv) != 2:
        raise SystemExit(__doc__)
    source = Path(sys.argv[1]).resolve(strict=True)
    qa.check(source.is_file() and source.suffix.lower() == ".exe", "Expected FileSkiff.exe")
    exercise(source, False)
    exercise(source, True)
