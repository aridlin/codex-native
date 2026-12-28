"""Check explicit navigation to a saved Codex reading position after startup."""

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
    directory = Path("STATE_HOME/codex-native/last-chat")
    directory.mkdir(mode=0o700, parents=True)
    owner = hashlib.sha256(b'["user","workspace"]').hexdigest()
    row = hashlib.sha256(b"old\0text").hexdigest()
    visit = dict(thread="saved", position=dict(row=f"message-{row}", height=100, offset=0))
    snapshot = directory / f"{owner}.json"
    snapshot.write_text(json.dumps(dict(version=1, last=visit)))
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
                    dict(type="agentMessage", id="text", text="Earlier" if older else "New result\n" * 100)])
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
    for event, key in [(X.KeyPress, "Alt_L"), (X.KeyPress, "Left"),
                       (X.KeyRelease, "Left"), (X.KeyRelease, "Alt_L")]:
        xtest.fake_input(screen, event, screen.keysym_to_keycode(XK.string_to_keysym(key)))
    screen.sync()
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
        raise SystemExit("Usage: python3 tests/last_chat.py PATH_TO_BINARY")
    if sys.argv[1] == "--mock":
        backend()
    else:
        for different in (False, True):
            with tempfile.TemporaryDirectory(prefix="native-last-chat-") as tmp:
                home = Path(tmp)
                if different:
                    (home / "other").touch()
                mock = home / "mock-codex"
                command = shlex.join([sys.executable, "-B", str(Path(__file__).resolve()), "--mock"])
                mock.write_text(f"#!/bin/sh\nexec {command}\n")
                mock.chmod(0o700)
                run_test(Path(sys.argv[1]).resolve(strict=True), home, exercise)
        print("PASS Last chat, explicit Back, older page, unread revision and workspace isolation")
