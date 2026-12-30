"""Usage: python -B tools/test_desktop_weather_windows.py <FileSkiff.exe> [--live]

The default run never calls a weather service. --live fetches a single public
sample coordinate with Open-Meteo and checks that a restart reuses its cache.
Every message goes to a validated test HWND on a private, non-input desktop.
"""
from contextlib import ExitStack
from pathlib import Path
import ctypes as c
import json
import shutil
import sys
import time

import test_desktop_peek_windows as qa
from test_desktop_widgets_windows import WidgetDesktop, center, hit

send_menu = qa.api(qa.user, "SendMessageTimeoutW", c.c_ssize_t, qa.H, c.c_uint,
                   c.c_size_t, c.c_ssize_t, c.c_uint, c.c_uint, c.POINTER(c.c_size_t))
menu_count = qa.api(qa.user, "GetMenuItemCount", c.c_int, qa.H)
menu_text = qa.api(qa.user, "GetMenuStringW", c.c_int, qa.H, c.c_uint, c.c_wchar_p, c.c_int, c.c_uint)
menu_state = qa.api(qa.user, "GetMenuState", c.c_uint, qa.H, c.c_uint, c.c_uint)


def card(f):
    return f["weather"]["cards"][0]


class WeatherDesktop(WidgetDesktop):
    def visible(self, cls, exclude=None):
        return next((h for h in self.windows() if h != exclude and
                     qa.is_visible(h) and qa.class_name(h) == cls), None)

    def choose(self, menu, label, submenu=False):
        self.verify(menu)
        assert qa.gui(self.canvas).menu == self.canvas
        user_menu = c.c_size_t()
        assert send_menu(menu, 0x1E1, 0, 0, 2, 750, c.byref(user_menu))
        handle = user_menu.value
        names = []
        for i in range(menu_count(handle)):
            buf = c.create_unicode_buffer(240)
            menu_text(handle, i, buf, len(buf), 0x400)
            names.append(buf.value)
        n = names.index(label)
        for _ in range(len(names)+1):
            self.verify(menu)
            active = [i for i in range(len(names)) if menu_state(handle, i, 0x400) & 128]
            if active == [n]:
                self.send(menu, 0x100, 39 if submenu else 13, 1)
                return
            self.send(menu, 0x100, 38 if active and active[0] > n else 40, 1)
            time.sleep(.09)
        raise RuntimeError("Could not select " + label)

    def menu_at(self, x, y):
        for msg, buttons in ((0x204, 2), (0x205, 0)):
            self.send(self.canvas, msg, buttons, x | (y << 16))
        return qa.wait(lambda: self.visible("#32768"), "context menu")

    def add(self):
        initial = self.frame()
        assert not any(initial["weather"].values())
        x, y = int(initial["width"] * .86), initial["height"] // 2
        assert not any(r["x"] <= x < r["x"]+r["w"] and r["y"] <= y < r["y"]+r["h"]
                       for r in initial["hits"])
        menu = self.menu_at(x, y)
        self.choose(menu, "Add widget", True)
        sub = qa.wait(lambda: self.visible("#32768", menu), "widget submenu")
        self.choose(sub, "Weather…")
        prompt = qa.wait(lambda: self.visible("Zed::Window"), "location picker", 12)
        time.sleep(.65)
        # Coordinates bypass geocoding, even for a live test.
        for ch in "30.27,120.15":
            self.send(prompt, 0x102, ord(ch), 1)
        time.sleep(.2)
        for confirm in (False, True):
            self.send(prompt, 0x100, 13, 0x1C0001)
            # Confirmation closes the picker on key-down. Do not target a
            # freed HWND with a trailing message after it has been destroyed.
            if not confirm:
                self.send(prompt, 0x101, 13, 0xC01C0001)
            time.sleep(.35)
        qa.wait(lambda: not self.visible("Zed::Window"), "location accepted")
        return self.wait_frame(lambda f: f["weather"]["cards"] and
                               (card(f)["ready"] or (card(f)["error"] and not card(f)["retrying"])), "forecast or offline", 52)

    def remove(self, frame, widget):
        menu = self.menu_at(*center(hit(frame, "header", window=widget)))
        self.choose(menu, "Remove weather widget")
        f = self.wait_frame(lambda f: not f["weather"]["cards"], "weather removed")
        assert len(f["windows"]) == 1

    def check_expanded(self, frame, widget):
        """Move away for longer than the auto-fold grace period."""
        self.point(hit(frame, "header", window=widget))
        self.leave()
        time.sleep(.80)
        after = self.frame()
        assert not after["windows"][1]["folded"]
        assert after["windows"][1]["h"] == frame["windows"][1]["h"]
        assert hit(after, "tool", window=widget, tool="source")
        return after


def exercise(source, live):
    with qa.workspace() as tmp:
        exe = tmp / "FileSkiff.exe"
        shutil.copyfile(source, exe)
        scope, store, paths = qa.fixture(tmp, exe)
        config = store / "desktop.json"
        cache = store / "weather-cache.json"
        original = json.loads(config.read_bytes())
        original["desktop"]["layout"]["windows"][0]["board"] = dict(x=.1, y=.05, w=.38, h=.43)
        config.write_text(json.dumps(original), encoding="utf8")
        with ExitStack() as stack:
            q = WeatherDesktop(stack, tmp, exe, scope, store, weather=live)
            f = q.add()
            assert card(f)["ready"] == live and card(f)["error"] != live, f["weather"]
            calls = f["weather"]["requests"]
            assert calls in ((1, 2) if live else (2,))
            saved = json.loads(config.read_bytes())
            spec = saved["desktop"]["layout"]["windows"][1]
            assert spec["kind"] == "weather" and not spec["ids"] and spec["autoFold"] is False
            assert spec["opacity"] == 0.40
            assert not spec.get("windowLocked")
            assert saved["groups"] == original["groups"] and paths[1].exists()
            widget = spec["id"]
            q.check_expanded(f, widget)
            assert json.loads(config.read_bytes()) == saved
        with ExitStack() as stack:
            q = WeatherDesktop(stack, tmp, exe, scope, store)
            q.counter = 1000
            f = q.wait_frame(lambda a: card(a)["ready"] or card(a)["error"], "restart pinned")
            f = q.check_expanded(f, widget)
            assert json.loads(config.read_bytes()) == saved
            if live:
                assert f["weather"]["cacheHits"] == 1 and f["weather"]["requests"] == 0
            menu = q.menu_at(*center(hit(f, "header", window=widget)))
            q.choose(menu, "Auto-collapse")
            rolled = q.wait_frame(lambda a: a["windows"][1]["folded"], "auto-fold")
            q.leave()
            time.sleep(.1)
            q.point(hit(rolled, "header", window=widget))
            expanded = q.wait_frame(lambda a: not a["windows"][1]["folded"], "hover reveal")
            if live:
                assert card(expanded)["items"] == [24, 7]
                q.click(hit(expanded, "tool", tool="weather-next"))
                later = q.wait_frame(lambda a: card(a)["page"] == 1, "hourly paging")
                q.click(hit(later, "tool", tool="daily"))
                q.wait_frame(lambda a: card(a)["daily"], "daily forecast")
            q.leave()
            again = q.wait_frame(lambda a: a["windows"][1]["folded"], "refold")
            assert again["weather"]["requests"] == f["weather"]["requests"]
            assert cache.exists() == live
            opted = json.loads(config.read_bytes())
            assert opted["desktop"]["layout"]["windows"][1] == dict(spec, autoFold=True)
        with ExitStack() as stack:
            q = WeatherDesktop(stack, tmp, exe, scope, store)
            q.counter = 2000
            folded = q.wait_frame(lambda a: a["windows"][1]["folded"], "restart opted in")
            q.point(hit(folded, "header", window=widget))
            expanded = q.wait_frame(lambda a: not a["windows"][1]["folded"], "reveal after restart")
            q.click(hit(expanded, "tool", window=widget, tool="fold"))
            qa.wait(lambda: json.loads(config.read_bytes())["desktop"]["layout"]["windows"][1] == spec,
                    "pin and preserve position")
            f = q.check_expanded(expanded, widget)
            q.remove(f, widget)
            if live:
                qa.wait(lambda: not json.loads(cache.read_bytes())["forecasts"], "purged cache")
            updated = json.loads(config.read_bytes())
            assert updated["groups"] == original["groups"] and paths[1].exists()
            assert updated["desktop"]["layout"]["windows"] == original["desktop"]["layout"]["windows"]
    print("Weather defaults to expanded; opt-in fold, hover, restarts, repin and removal passed",
          "(live and warm cache)" if live else "(offline)")


if __name__ == "__main__":
    if not __debug__ or sys.platform != "win32" or len(sys.argv) < 2 or sys.argv[2:] not in ([], ["--live"]):
        raise SystemExit(__doc__)
    source = Path(sys.argv[1]).resolve(strict=True)
    qa.check(source.is_file() and source.suffix.lower() == ".exe", "Expected FileSkiff.exe")
    exercise(source, len(sys.argv) == 3)
