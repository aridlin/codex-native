"""Exercise approval routing and the real deferral timer on a private display."""

import json
import os
import shlex
import sys
import tempfile
import time
from pathlib import Path

from reconnect import run_test, wait


def backend():
    thread, turn = "thread-one", "turn-one"

    def send(**event):
        print(json.dumps(event), flush=True)

    def request(number, command):
        send(id=number, method="item/commandExecution/requestApproval",
             params=dict(threadId=thread, turnId=turn, itemId=f"item-{number}",
                         kind="command", command=command, cwd=os.getcwd()))

    steers = 0
    with open("requests", "w", buffering=1) as log:
        for line in sys.stdin:
            log.write(line)
            event = json.loads(line)
            method = event.get("method")
            if not method:
                send(method="serverRequest/resolved",
                     params=dict(threadId=thread, requestId=event["id"]))
                if event["id"] == 103:
                    request(104, "cat guide.txt")
                if event["id"] == 104:
                    request(105, "cat guide.txt")
                continue
            if "id" not in event:
                continue
            result = {}
            if method == "account/read":
                result = dict(account=dict(type="chatgpt", planType="pro"), userId="one",
                              workspaceRouting=dict(chatgptAccountId="example"))
            elif method in ("thread/list", "model/list"):
                result = dict(data=[])
            elif method == "thread/start":
                result = dict(thread=dict(id=thread, cwd=os.getcwd()), sandbox=dict(type="readOnly"),
                              approvalPolicy="on-request",
                              approvalsReviewer=event["params"]["approvalsReviewer"])
            elif method == "turn/start":
                result = dict(turn=dict(id=turn))
            send(id=event["id"], result=result)
            if method == "turn/start":
                request(101, "cat guide.txt")
                send(id=102, method="item/permissions/requestApproval",
                     params=dict(threadId=thread, turnId=turn, itemId="access",
                                 permissions=dict(network=dict(enabled=True))))
            if method == "turn/steer":
                steers += 1
                if steers == 2:
                    request(103, "cat other.txt")


def exercise(app, screen, home, _mock):
    from Xlib import X, XK
    from Xlib.error import BadWindow
    from Xlib.ext import xtest

    def window(name):
        for w in screen.screen().root.query_tree().children:
            try:
                if w.get_attributes().map_state == X.IsViewable and w.get_wm_name() == name:
                    return w
            except BadWindow:
                continue

    def key(name):
        code = screen.keysym_to_keycode(XK.string_to_keysym(name))
        for event in (X.KeyPress, X.KeyRelease):
            xtest.fake_input(screen, event, code)
        screen.sync()
        time.sleep(0.06)

    def click(x, y):
        xtest.fake_input(screen, X.MotionNotify, x=x, y=y)
        screen.sync()
        time.sleep(0.06)
        for event in (X.ButtonPress, X.ButtonRelease):
            xtest.fake_input(screen, event, 1)
        screen.sync()
        time.sleep(0.30)

    def calls():
        assert app.poll() is None
        log = home / "requests"
        if not log.exists():
            return []
        return [json.loads(s) for s in log.read_text().splitlines() if s.endswith("}")]

    def replies():
        return [(q["id"], q["result"]) for q in calls() if "result" in q]

    def steers():
        return [q["params"] for q in calls() if q.get("method") == "turn/steer"]

    main = wait(lambda: window("Codex Native"), "main window")
    main.configure(width=850, height=565)
    main.set_input_focus(X.RevertToParent, X.CurrentTime)
    screen.sync()
    wait(lambda: any(q.get("method") == "thread/list" for q in calls()), "ready")
    time.sleep(0.6)
    for symbol in "test":
        key(symbol)
    started = time.monotonic()
    key("Return")
    wait(lambda: any(q.get("method") == "turn/start" for q in calls()), "turn")
    time.sleep(0.55)
    key("F7")
    panel = wait(lambda: window("Approvals"), "approval window")
    panel.set_input_focus(X.RevertToParent, X.CurrentTime)
    screen.sync()
    size = panel.get_geometry()
    assert size.width <= 850 and size.height <= 565
    foot = size.height - 30
    time.sleep(0.5)
    assert not replies()
    click(103, 161)  # second request
    click(size.width - 80, foot)
    permitted = (102, dict(permissions=dict(network=dict(enabled=True)), scope="turn"))
    assert replies() == [permitted], replies()
    click(size.width - 80, foot)  # stale pointer position
    assert replies() == [permitted]
    click(102, 93)
    wait(lambda: len(steers()) == 1, "thirty-second deferral", timeout=35)
    assert time.monotonic() - started >= 29.8
    decline = dict(decision="decline")
    assert replies() == [permitted, (101, decline)]
    click(size.width - 80, foot)
    assert len(steers()) == 1
    click(102, 93)  # select deferred request, authorize one retry
    click(size.width - 80, foot)
    wait(lambda: len(steers()) == 2, "explicit retry")
    for p in steers():
        assert p["threadId"] == "thread-one" and p["expectedTurnId"] == "turn-one"
    assert "cat guide.txt" in steers()[1]["input"][0]["text"]
    assert len(replies()) == 2  # changed command still needs its own decision
    click(102, 93)
    click(size.width - 192, foot)
    wait(lambda: len(replies()) >= 4, "matching retry")
    assert replies()[2:] == [(103, decline), (104, dict(decision="accept"))]
    time.sleep(0.5)
    assert len(replies()) == 4  # matching retry grant was consumed once
    assert sum(q.get("method") == "turn/start" for q in calls()) == 1


if __name__ == "__main__":
    if len(sys.argv) != 2 or not __debug__:
        raise SystemExit("Usage: python3 tests/approvals.py PATH_TO_BINARY")
    if sys.argv[1] == "--mock":
        backend()
    else:
        with tempfile.TemporaryDirectory(prefix="native-approvals-") as tmp:
            home = Path(tmp)
            mock = home / "mock-codex"
            command = shlex.join([sys.executable, "-B", str(Path(__file__).resolve()), "--mock"])
            mock.write_text(f"#!/bin/sh\nexec {command}\n")
            mock.chmod(0o700)
            run_test(Path(sys.argv[1]).resolve(strict=True), home, exercise)
        print("PASS approval routing, 30-second timeout, stale clicks and one matching retry")
