"""Use physical X11 input to cycle, detach and dock independent chat drafts."""

import json
import shlex
import sys
import tempfile
import time
from pathlib import Path

from reconnect import run_test, wait


def backend():
    with open("requests", "a", buffering=1) as log:
        print("started", file=log)
        for line in sys.stdin:
            request = json.loads(line)
            method = request.get("method")
            if not method:
                continue
            print(method, file=log)
            if "id" not in request:
                continue
            result = {}
            if method == "account/read":
                result = dict(account=None, requiresOpenaiAuth=False)
            elif method in ("thread/list", "model/list", "threadSection/list"):
                result = dict(data=[], nextCursor=None)
            print(json.dumps(dict(id=request["id"], result=result)), flush=True)


def exercise(app, screen, home, _mock):
    from Xlib import X, XK, error
    from Xlib.ext import xtest
    from Xlib.protocol import event

    root = screen.screen().root
    ctrl = ("Control_L",)
    both = ("Control_L", "Shift_L")

    def requests():
        assert app.poll() is None
        log = home / "requests"
        return log.read_text().splitlines() if log.exists() else []

    def windows():
        result = []
        for w in root.query_tree().children:
            try:
                if w.get_attributes().map_state == X.IsViewable and w.get_geometry().width > 500:
                    result.append(w)
            except (error.BadWindow, error.BadDrawable):
                continue
        return result

    def focus(w):
        w.configure(stack_mode=X.Above)
        w.set_input_focus(X.RevertToParent, X.CurrentTime)
        screen.sync()
        time.sleep(0.25)

    def key(name, mods=()):
        def emit(event, symbol):
            xtest.fake_input(screen, event, screen.keysym_to_keycode(XK.string_to_keysym(symbol)))
        for mod in mods:
            emit(X.KeyPress, mod)
        emit(X.KeyPress, name)
        emit(X.KeyRelease, name)
        for mod in reversed(mods):
            emit(X.KeyRelease, mod)
        screen.sync()
        time.sleep(0.25 if mods else 0.03)

    def draft(expected):
        # A stale clipboard must never satisfy the next check. Only the test
        # display and its private clipboard are involved.
        owner = root.create_window(0, 0, 1, 1, 0, X.CopyFromParent)
        clipboard = screen.intern_atom("CLIPBOARD")
        text = screen.intern_atom("UTF8_STRING")
        prop = screen.intern_atom("TEST_SELECTION")
        try:
            owner.set_selection_owner(clipboard, X.CurrentTime)
            screen.sync()
            key("a", ctrl)
            key("c", ctrl)
            wait(lambda: screen.get_selection_owner(clipboard) != owner, "new selection")
            owner.convert_selection(clipboard, text, prop, X.CurrentTime)
            screen.sync()
            data = wait(lambda: owner.get_full_property(prop, text), "copied draft")
            assert data.value.decode() == expected, (expected, data.value)
            key("End")
        finally:
            owner.destroy()
            screen.sync()

    wait(lambda: "thread/list" in requests(), "synthetic backend")
    main = wait(lambda: next(iter(windows()), None), "main window")
    main.configure(width=850, height=565)
    focus(main)
    for i, word in enumerate(("meadow", "garden", "pond")):
        if i:
            key("t", ctrl)
        for char in word:
            key(char)
        draft(word)

    # A compositor can tile the window in a single step. The previous
    # sidebar and titlebar must not push the window back to their minimum.
    for width, height in [(1120, 700), (620, 460), (850, 565)]:
        main.configure(width=width, height=height)
        screen.sync()
        wait(lambda: main.get_geometry().width == width, "window resize")
        draft("pond")
        geom = main.get_geometry()
        assert (geom.width, geom.height) == (width, height), (geom.width, geom.height)
        assert main.get_wm_normal_hints().min_width <= 620

    # Three tabs distinguish forward and reverse, including wraparound.
    for mods, expected in [(ctrl, "meadow"), (both, "pond"), (both, "garden"), (ctrl, "pond")]:
        key("Tab", mods)
        draft(expected)

    for digit, expected in [("1", "meadow"), ("8", "meadow"), ("2", "garden"), ("9", "pond")]:
        key(digit, ctrl)
        draft(expected)

    key("w", both)
    detached = wait(lambda: next((w for w in windows() if w.id != main.id), None), "pop-out")
    focus(main)
    draft("garden")
    focus(detached)
    draft("pond")
    key("s")
    draft("ponds")
    key("w", both)
    wait(lambda: [w.id for w in windows()] == [main.id], "dock in original window")
    focus(main)
    draft("ponds")
    for word in ("meadow", "garden", "ponds"):
        key("Tab", ctrl)
        draft(word)

    # Closing a dirty tab keeps the draft and its position. Both reopening
    # paths must work without creating a chat or resuming a task.
    key("2", ctrl)
    key("w", ctrl)
    key("t", ("Alt_L", "Shift_L"))
    draft("garden")
    key("2", ctrl)
    draft("garden")
    key("w", ctrl)
    key("F10")
    picker = wait(lambda: next((w for w in windows() if w.id != main.id), None), "tab search")
    focus(picker)
    for char in "garden":
        key(char)
    key("Return")
    wait(lambda: [w.id for w in windows()] == [main.id], "restore from search")
    focus(main)
    draft("garden")
    key("Tab", ctrl)
    draft("ponds")
    calls = requests()
    assert calls.count("started") == 1
    assert not set(calls).intersection({
        "thread/start", "thread/resume", "thread/turns/list", "turn/start", "turn/steer"
    }), calls

    # A blank fourth tab and a detached editor must not bring up a quit
    # dialog. Make an edit immediately before close to exercise the flush.
    key("t", ctrl)
    key("space")
    key("1", ctrl)
    key("w", both)
    child = wait(lambda: next((w for w in windows() if w.id != main.id), None), "draft window")
    focus(child)
    key("End")
    key("s")
    main.send_event(event.ClientMessage(
        window=main, client_type=screen.intern_atom("WM_PROTOCOLS"),
        data=(32, [screen.intern_atom("WM_DELETE_WINDOW"), X.CurrentTime, 0, 0, 0]),
    ))
    screen.flush()
    assert app.wait(timeout=12) == 0
    state = home / "STATE_HOME/codex-native/drafts"
    saved, = state.glob("*.json")
    assert saved.stat().st_mode & 0o777 == 0o600
    rows = json.loads(saved.read_text())["drafts"]
    assert sorted(row["text"] for row in rows) == ["garden", "meadows", "ponds"]


if __name__ == "__main__":
    if len(sys.argv) != 2 or not __debug__:
        raise SystemExit("Usage: python3 -B tests/tabs.py PATH_TO_BINARY")
    if sys.argv[1] == "--mock":
        backend()
    else:
        with tempfile.TemporaryDirectory(prefix="native-tabs-") as tmp:
            home = Path(tmp)
            mock = home / "mock-codex"
            command = shlex.join([sys.executable, "-B", str(Path(__file__).resolve()), "--mock"])
            mock.write_text(f"#!/bin/sh\nexec {command}\n")
            mock.chmod(0o700)
            run_test(Path(sys.argv[1]).resolve(strict=True), home, exercise)
        print("PASS tab search, reopening drafts, numbered tabs, cycling, docking, autosave and whitespace filtering")
