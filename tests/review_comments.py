"""Add an unsent review comment to a saved Codex chat using only keys."""

import json
import shlex
import sys
import tempfile
import time
from pathlib import Path

from reconnect import run_test, wait


def backend():
    change = dict(path="src/layout.rs", kind={"type": "update"},
                  diff="@@ -10,3 +10,4 @@\n fn layout() {\n-    let gap = 16;\n"
                       "+    let gap = 8;\n+    let compact = true;\n }\n")
    item = dict(type="fileChange", id="edit", status="completed", changes=[change])
    with open("requests", "w", buffering=1) as log:
        for line in sys.stdin:
            req = json.loads(line)
            method = req.get("method")
            if not method or "id" not in req:
                continue
            print(method, file=log)
            result = {}
            if method == "account/read":
                result = dict(account=None, requiresOpenaiAuth=False)
            elif method == "thread/list":
                result = dict(data=[dict(id="saved", name="Layout", cwd=str(Path.cwd()))])
            elif method == "thread/turns/list":
                result = dict(data=[dict(id="saved-turn", status="completed", items=[item])])
            elif method in ("model/list", "threadSection/list", "thread/queue/list"):
                result = dict(data=[])
            print(json.dumps(dict(id=req["id"], result=result)), flush=True)


def exercise(app, screen, home, _mock):
    from Xlib import X, XK, error
    from Xlib.ext import xtest

    def calls():
        assert app.poll() is None
        log = home / "requests"
        return log.read_text().splitlines() if log.exists() else []

    def window(name):
        for w in screen.screen().root.query_tree().children:
            try:
                if w.get_attributes().map_state == X.IsViewable and w.get_wm_name() == name:
                    return w
            except error.BadWindow:
                continue
        return None

    def focus(w):
        w.set_input_focus(X.RevertToParent, X.CurrentTime)
        screen.sync()
        time.sleep(0.35)

    def key(name, *mods):
        def event(symbol, kind):
            xtest.fake_input(screen, kind, screen.keysym_to_keycode(XK.string_to_keysym(symbol)))
        for symbol in (*mods, name):
            event(symbol, X.KeyPress)
        for symbol in reversed((*mods, name)):
            event(symbol, X.KeyRelease)
        screen.sync()
        time.sleep(0.18 if mods else 0.06)

    def saved():
        state = home / "STATE_HOME/codex-native/drafts"
        return [r["text"] for f in state.glob("*.json")
                for r in json.loads(f.read_text())["drafts"]]

    ctrl, shift = "Control_L", "Shift_L"
    wait(lambda: "thread/list" in calls(), "backend")
    main = wait(lambda: window("Codex Native"), "main window")
    focus(main)
    key("k", ctrl)
    for _ in range(6):
        key("Tab")
    key("Return")
    wait(lambda: "thread/turns/list" in calls(), "saved conversation")
    main.configure(width=850, height=565)
    focus(main)
    key("slash")
    for ch in "diff":
        key(ch)
    key("Return")
    time.sleep(0.7)
    key("Home", ctrl)
    for _ in range(3):
        key("Down")
    # End at the start of the context line. It should be excluded.
    key("Down", shift)
    key("Down", shift)
    key("m", ctrl, shift)
    focus(wait(lambda: window("Review comment"), "comment editor"))
    for ch in "explain":
        key(ch)
    key("Return", ctrl)
    wait(lambda: not window("Review comment"), "add to draft")
    expected = ("Review comment · src/layout.rs · new 11–12\n"
                "> +    let gap = 8;\n> +    let compact = true;\n\nexplain")
    wait(lambda: saved() == [expected], "exact autosaved comment")
    focus(main)
    key("z", ctrl)
    wait(lambda: not saved(), "one undo")
    assert not set(calls()) & {"turn/start", "turn/steer", "thread/start", "thread/resume"}


if __name__ == "__main__":
    if len(sys.argv) != 2 or not __debug__:
        raise SystemExit("Usage: python3 -B tests/review_comments.py PATH_TO_BINARY")
    if sys.argv[1] == "--mock":
        backend()
    else:
        with tempfile.TemporaryDirectory(prefix="native-review-") as tmp:
            home = Path(tmp)
            mock = home / "mock-codex"
            command = shlex.join([sys.executable, "-B", str(Path(__file__).resolve()), "--mock"])
            mock.write_text(f"#!/bin/sh\nexec {command}\n")
            mock.chmod(0o700)
            run_test(Path(sys.argv[1]).resolve(strict=True), home, exercise)
        print("PASS comment selection, exact autosaved draft, one undo and no submission")
