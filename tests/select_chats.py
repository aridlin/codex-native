"""Verify that Select chats checks old selections before archiving."""

import json
import os
import shlex
import sys
import tempfile
import time
from pathlib import Path

from reconnect import run_test, wait


def backend():
    def row(name):
        state = "active" if name == "running" else "notLoaded"
        return dict(id=name, name=name, cwd=os.getcwd(), updatedAt=32,
                    status=dict(type=state), ephemeral=False)

    names = ["running", "busy", "renamed", "updated", "other", "idle"]
    with open("requests", "w", buffering=1) as log:
        for line in sys.stdin:
            request = json.loads(line)
            method = request.get("method")
            if not method or "id" not in request:
                continue
            thread = (request.get("params") or {}).get("threadId", "")
            print(method, thread, file=log)
            result = {}
            if method == "account/read":
                result = dict(account=dict(type="chatgpt", planType="pro"), userId="one",
                              workspaceRouting=dict(chatgptAccountId="example"))
            elif method == "thread/list":
                result = dict(data=[row(name) for name in names])
            elif method == "model/list":
                result = dict(data=[])
            elif method == "thread/read":
                assert request["params"]["includeTurns"] is False
                saved = row(thread)
                if Path("hold").exists():
                    wait(lambda: not Path("hold").exists(), "release saved chat")
                if thread == "busy":
                    saved["status"]["type"] = "active"
                elif thread == "renamed":
                    saved["name"] = "changed"
                elif thread == "updated":
                    saved["updatedAt"] += 1
                elif thread == "other":
                    saved["id"] = "different"
                result = dict(thread=saved)
            elif method == "thread/archive":
                names.remove(thread)
            print(json.dumps(dict(id=request["id"], result=result)), flush=True)


def exercise(app, screen, home, _mock):
    from Xlib import X, XK
    from Xlib.ext import xtest

    def requests(method):
        assert app.poll() is None
        log = home / "requests"
        if not log.exists():
            return []
        return [s[len(method) + 1:] for s in log.read_text().splitlines() if s.startswith(method + " ")]

    def key(name):
        code = screen.keysym_to_keycode(XK.string_to_keysym(name))
        for event in (X.KeyPress, X.KeyRelease):
            xtest.fake_input(screen, event, code)
        screen.sync()
        time.sleep(0.35)

    def click(x, y):
        xtest.fake_input(screen, X.MotionNotify, x=x, y=y)
        screen.sync()
        time.sleep(0.05)
        for event in (X.ButtonPress, X.ButtonRelease):
            xtest.fake_input(screen, event, 1)
        screen.sync()
        time.sleep(0.30)

    def review():
        key("F8")
        window = wait(lambda: next((w for w in screen.screen().root.query_tree().children
                                    if w.get_attributes().map_state == X.IsViewable
                                    and w.get_wm_name() == "Select chats"), None), "Select chats")
        size = window.get_geometry()
        assert size.width <= 850 and size.height <= 565
        window.set_input_focus(X.RevertToParent, X.CurrentTime)
        screen.sync()
        click(size.width - 170, 72)  # Select shown
        click(size.width - 60, size.height - 30)
        return size

    wait(lambda: requests("thread/list"), "loading test chats")
    time.sleep(0.65)
    review()
    key("Escape")  # Back to selection
    key("Escape")  # Close
    assert not requests("thread/read") and not requests("thread/archive")
    hold = home / "hold"
    hold.touch()
    size = review()
    click(size.width - 60, size.height - 30)
    wait(lambda: requests("thread/read"), "first preflight")
    click(48, size.height - 30)  # Stop while the read is pending
    hold.unlink()
    wait(lambda: len(requests("thread/list")) >= 2, "stopped batch")
    assert len(requests("thread/read")) == 1 and not requests("thread/archive")
    key("Escape")
    size = review()
    click(size.width - 60, size.height - 30)
    wait(lambda: len(requests("thread/list")) >= 3, "completed batch")
    reads = requests("thread/read")[1:]
    assert sorted(reads) == ["busy", "idle", "other", "renamed", "updated"], (reads, requests("thread/archive"))
    assert requests("thread/archive") == ["idle"]
    assert not requests("turn/start") and not requests("thread/resume")


if __name__ == "__main__":
    if len(sys.argv) != 2 or not __debug__:
        raise SystemExit("Usage: python3 tests/select_chats.py PATH_TO_BINARY")
    if sys.argv[1] == "--mock":
        backend()
    else:
        with tempfile.TemporaryDirectory(prefix="native-select-") as tmp:
            home = Path(tmp)
            mock = home / "mock-codex"
            command = shlex.join([sys.executable, "-B", str(Path(__file__).resolve()), "--mock"])
            mock.write_text(f"#!/bin/sh\nexec {command}\n")
            mock.chmod(0o700)
            run_test(Path(sys.argv[1]).resolve(strict=True), home, exercise)
        print("PASS archive confirmation, Stop, busy, renamed, updated and mismatched threads")
