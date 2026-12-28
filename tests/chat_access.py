"""Switch access between turns and reject an overbroad verification reply."""

import json
import shlex
import sys
import tempfile
import time
from pathlib import Path

from reconnect import run_test, wait


def backend():
    def send(**message):
        print(json.dumps(message), flush=True)

    cwd = str(Path.cwd())
    policy = dict(type="readOnly", networkAccess=False)
    changes = 0
    with open("requests", "w", buffering=1) as log:
        for line in sys.stdin:
            request = json.loads(line)
            if "id" not in request:
                continue
            log.write(line)
            method = request.get("method")
            params = request.get("params") or {}
            result = {}
            if method == "account/read":
                result = dict(account=None, requiresOpenaiAuth=False)
            elif method in ("thread/list", "model/list"):
                result = dict(data=[])
            elif method == "thread/settings/update":
                # Acknowledgement alone does not confirm the requested policy.
                policy = params["sandboxPolicy"]
                changes += 1
            elif method == "thread/queue/list":
                result = dict(data=[], nextCursor=None)
            elif method in ("thread/start", "thread/resume"):
                if "sandbox" in params:
                    cwd = params["cwd"]
                    policy = dict(type="readOnly", networkAccess=False)
                elif changes == 3:
                    policy["networkAccess"] = True
                result = dict(thread=dict(id="chat", cwd=cwd, status=dict(type="idle")),
                              cwd=cwd, runtimeWorkspaceRoots=[cwd], sandbox=policy,
                              approvalsReviewer="auto_review", approvalPolicy="on-request")
            elif method == "turn/start":
                turn = f"turn-{request['id']}"
                result = dict(turn=dict(id=turn))
            send(id=request["id"], result=result)
            if method == "turn/start":
                send(method="turn/completed",
                     params=dict(threadId="chat", turn=dict(id=turn, status="completed")))


def exercise(app, screen, home, _mock):
    from Xlib import X, XK
    from Xlib.ext import xtest

    def requests(method):
        assert app.poll() is None
        path = home / "requests"
        if not path.exists():
            return []
        rows = (json.loads(s) for s in path.read_text().splitlines() if s.endswith("}"))
        return [r["params"] for r in rows if r.get("method") == method]

    def key(name):
        code = screen.keysym_to_keycode(XK.string_to_keysym(name))
        for event in (X.KeyPress, X.KeyRelease):
            xtest.fake_input(screen, event, code)
        screen.sync()
        time.sleep(0.05)

    def click(x, y):
        xtest.fake_input(screen, X.MotionNotify, x=x, y=y)
        for event in (X.ButtonPress, X.ButtonRelease):
            xtest.fake_input(screen, event, 1)
        screen.sync()
        time.sleep(0.32)

    wait(lambda: requests("thread/list"), "ready")
    main = wait(lambda: next((w for w in screen.screen().root.query_tree().children
                              if w.get_attributes().map_state == X.IsViewable
                              and w.get_wm_name() == "Codex Native"), None), "main window")
    main.configure(x=0, y=0, width=850, height=565)
    main.set_input_focus(X.RevertToParent, X.CurrentTime)
    screen.sync()
    time.sleep(0.6)
    key("a")
    key("Return")
    wait(lambda: requests("turn/start"), "first turn")
    assert requests("thread/start")[0]["sandbox"] == "read-only"
    turn = requests("turn/start")[0]
    assert turn["input"][0]["text"] == "a"
    context = turn["additionalContext"]
    assert context["codex-native.desktop"]["kind"] == "application"
    assert "outputs/" in context["codex-native.projectless"]["value"]

    for n, draft in enumerate("bcd", 1):
        write = n != 2
        time.sleep(0.5)
        click(120, 530)
        key(draft)
        click(355, 24)  # Compact chat settings
        click(300, 158)
        click(300, 240 if write else 205)
        wait(lambda: len(requests("thread/resume")) >= n, "access verification")
        assert requests("thread/resume")[-1] == dict(threadId="chat", excludeTurns=True)
        change = requests("thread/settings/update")[-1]
        assert change["threadId"] == "chat" and change["approvalPolicy"] == "on-request"
        assert change["approvalsReviewer"] == "auto_review"
        assert change["sandboxPolicy"]["type"] == ("workspaceWrite" if write else "readOnly")
        assert change["sandboxPolicy"]["networkAccess"] is False
        key("Escape")
        time.sleep(0.35)
        assert len(requests("turn/start")) == n
        click(770, 523)  # Only explicit Send may consume the draft.
        wait(lambda: len(requests("turn/start")) > n, "next turn")
        assert len(requests("thread/resume")) == (4 if n == 3 else n)

    # The third verification reported unexpected network access. The draft
    # must be sent only after a fresh attachment with read-only permissions.
    assert len(requests("thread/start")) == 1
    assert len(requests("thread/settings/update")) == 3
    assert requests("thread/resume")[-1]["sandbox"] == "read-only"
    assert [(t["threadId"], t["input"][0]["text"]) for t in requests("turn/start")] == [
        ("chat", c) for c in "abcd"]
    assert not requests("turn/steer")


if __name__ == "__main__":
    if len(sys.argv) != 2 or not __debug__:
        raise SystemExit("Usage: python3 tests/chat_access.py PATH_TO_BINARY")
    if sys.argv[1] == "--mock":
        backend()
    else:
        with tempfile.TemporaryDirectory(prefix="native-access-") as tmp:
            mock = Path(tmp) / "mock-codex"
            command = shlex.join([sys.executable, "-B", str(Path(__file__).resolve()), "--mock"])
            mock.write_text(f"#!/bin/sh\nexec {command}\n")
            mock.chmod(0o700)
            run_test(Path(sys.argv[1]).resolve(strict=True), Path(tmp), exercise)
        print("PASS idle chat access, draft preservation and read-only recovery after failed verification")
