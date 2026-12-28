"""A bookmark outside Recent must open the exact older reply without reading the latest."""

import hashlib
import json
import os
import shlex
import sys
import tempfile
import time
from pathlib import Path

from reconnect import run_test, wait


def backend():
    # Prepare the state between profile creation and the account reply.
    directory = Path("STATE_HOME/codex-native/bookmarks")
    directory.mkdir(mode=0o700, parents=True)
    owner = hashlib.sha256(b'["user","workspace"]').hexdigest()

    def mark(name, thread, turn):
        key = hashlib.sha256(f"{turn}\0text".encode()).hexdigest()
        return dict(name=name, thread=thread, message=f"message-{key}")

    links = [
        mark("Morning routes along the coast", "route", "one"),
        mark("Reed warblers in April", "migration", "two"),
        mark("Warbler counts by habitat", "saved", "old"),
        mark("Layout for the field journal", "journal", "four"),
        mark("An index of the illustrations", "journal", "five"),
    ]
    snapshot = directory / f"{owner}.json"
    snapshot.write_text(json.dumps(dict(version=1, replies=links)))
    snapshot.chmod(0o600)
    with open("requests", "w", buffering=1) as log:
        for line in sys.stdin:
            request = json.loads(line)
            method = request.get("method")
            if not method or "id" not in request:
                continue
            log.write(line)
            params = request.get("params") or {}
            result = {}
            if method == "account/read":
                workspace = "other" if Path("other").exists() else "workspace"
                result = dict(account=dict(type="chatgpt"), userId="user",
                              workspaceRouting=dict(chatgptAccountId=workspace))
            elif method == "thread/list":
                # The desired conversation is missing from the first page.
                result = dict(data=[])
                if params.get("includedThreadIds") == ["saved"]:
                    result["data"].append(dict(id="saved", cwd=os.getcwd(), name="Older chat"))
                    result["readStates"] = dict(saved=dict(
                        revision="new", firstUnread=dict(type="turn", turnId="fresh")))
            elif method == "thread/turns/list":
                older = params.get("cursor") == "before"
                turn = dict(id="old" if older else "fresh", status="completed", items=[
                    dict(type="agentMessage", id="text", text="Field notes" if older else "New result\n" * 100)])
                result = dict(data=[turn], nextCursor=None if older else "before")
            print(json.dumps(dict(id=request["id"], result=result)), flush=True)


def exercise(app, screen, home, _mock):
    from Xlib import X, XK
    from Xlib.ext import xtest

    def requests(method):
        assert app.poll() is None
        path = home / "requests"
        if not path.exists():
            return []
        rows = (json.loads(line) for line in path.read_text().splitlines())
        return [r.get("params") or {} for r in rows if r.get("method") == method]

    wait(lambda: requests("thread/list"), "initial thread list")
    time.sleep(0.55)
    assert len(requests("thread/list")) == 1
    assert not requests("thread/turns/list")
    window = next(w for w in screen.screen().root.query_tree().children
                  if w.get_attributes().map_state == X.IsViewable and w.get_geometry().width > 400)
    window.set_input_focus(X.RevertToParent, X.CurrentTime)
    screen.sync()
    def key(name):
        code = screen.keysym_to_keycode(XK.string_to_keysym(name))
        assert code
        for event in (X.KeyPress, X.KeyRelease):
            xtest.fake_input(screen, event, code)
        screen.sync()
        time.sleep(0.055)

    key("F9")

    def dialog():
        return next((w for w in screen.screen().root.query_tree().children
                     if w.get_attributes().map_state == X.IsViewable
                     and w.get_wm_name() == "Bookmarks"), None)

    wait(dialog, "bookmarks")
    pane = dialog()
    pane.set_input_focus(X.RevertToParent, X.CurrentTime)
    screen.sync()
    time.sleep(0.45)
    assert pane.get_geometry().width <= 850 and pane.get_geometry().height <= 565
    assert len(requests("thread/list")) == 1
    for ch in "warbler":
        key(ch)
    key("Down")
    key("Return")
    if (home / "other").exists():
        time.sleep(0.6)
        assert len(requests("thread/list")) == 1
        assert not requests("thread/turns/list")
    else:
        wait(lambda: len(requests("thread/turns/list")) >= 2, "previous page")
        time.sleep(0.6)
        lookup = requests("thread/list")[-1]
        assert lookup["currentAccountOnly"] and not lookup["archived"]
        assert lookup["includedThreadIds"] == ["saved"]
        assert [(r["threadId"], r.get("cursor")) for r in requests("thread/turns/list")] == [
            ("saved", None), ("saved", "before")]
    for method in ["thread/start", "turn/start", "thread/resume", "thread/readState/update"]:
        assert not requests(method), method


if __name__ == "__main__":
    if len(sys.argv) != 2 or not __debug__:
        raise SystemExit("Usage: python3 tests/bookmarks.py PATH_TO_BINARY")
    if sys.argv[1] == "--mock":
        backend()
    else:
        for different in (False, True):
            with tempfile.TemporaryDirectory(prefix="native-bookmarks-") as tmp:
                home = Path(tmp)
                if different:
                    (home / "other").touch()
                mock = home / "mock-codex"
                command = shlex.join([sys.executable, "-B", str(Path(__file__).resolve()), "--mock"])
                mock.write_text(f"#!/bin/sh\nexec {command}\n")
                mock.chmod(0o700)
                run_test(Path(sys.argv[1]).resolve(strict=True), home, exercise)
        print("PASS bookmarks, label search, keyboard selection, older reply, unread revision and workspace isolation")
