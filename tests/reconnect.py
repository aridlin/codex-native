"""Reproduce Codex process exits on a private X11 display.

Run python3 tests/reconnect.py PATH_TO_BINARY with python-xlib and Xvfb.
The backend and accounts are synthetic. No network or real profile is used.
"""

import json
import os
import secrets
import select
import shlex
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path


def wait(check, description, timeout=12):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = check()
        if value:
            return value
        time.sleep(0.04)
    raise AssertionError(f"Timed out waiting for {description}")


def backend():
    """Each launch reads its own account and records exactly what GTK sent."""
    run = Path("attempt").read_text()
    owner = "two" if run == "switched" else "one"
    thread = f"chat-{owner}"
    row = dict(id=thread, cwd=os.getcwd(), name="Test chat", updatedAt=1)
    # Lose the first connection before showing r1. Race its reload with r2.
    # The next interruption is a different chat with a stable revision r3.
    history_id = thread if run == "same" else "saved-one"
    saved = "turn-initial" if run == "same" else "turn-saved"
    revision = "r3" if run == "same" else "r1"
    reloads = 0

    def send(**message):
        print(json.dumps(message), flush=True)

    def lines():
        # Keep draining requests even while a decision is on screen. Stop
        # on demand without pretending to complete or interrupt the turn.
        pending = b""
        while True:
            if not select.select([sys.stdin], [], [], 0.05)[0]:
                if Path(f"drop-{run}").exists():
                    Path(f"gone-{run}").touch()
                    return
                continue
            packet = os.read(sys.stdin.fileno(), 65536)
            if not packet:
                return
            pending += packet
            while b"\n" in pending:
                line, pending = pending.split(b"\n", 1)
                yield line.decode() + "\n"

    with open(f"requests-{run}", "a", buffering=1) as log:
        for line in lines():
            log.write(line)
            req = json.loads(line)
            method = req.get("method")
            if not method or "id" not in req:
                continue
            result = {}
            if method == "account/read":
                # All requests made during this wait are buffered in stdin
                # and will still show up in the log after the reply.
                wait(Path(f"confirm-{run}").exists, "allowing account reply")
                if run == "failed":
                    send(id=req["id"], error=dict(code=-32000, message="Fixture unavailable"))
                    continue
                if run == "malformed":
                    # Missing both an account and authentication status. This
                    # must not be interpreted as a transition to a local user.
                    send(id=req["id"], result={})
                    continue
                result = dict(account=dict(type="chatgpt", planType="pro"), userId=owner,
                              requiresOpenaiAuth=True,
                              workspaceRouting=dict(chatgptAccountId=f"workspace-{owner}"))
                if run == "pending":
                    del result["workspaceRouting"]
            elif method == "thread/list":
                result = {"data": [], "nextCursor": None}
                if run in ("loading", "initial", "same"):
                    result["data"] = [dict(row, id=history_id)]
                    result["readStates"] = {
                        history_id: dict(revision=revision, firstUnread=dict(turnId=saved))}
            elif method == "thread/turns/list":
                if run == "loading":
                    return  # Die after opening an unread thread, before rendering anything.
                reloads += 1
                if run == "initial":
                    send(method="thread/readState/changed", params=dict(
                        threadId=history_id,
                        readState=dict(revision="r2", firstUnread=dict(turnId="newer"))))
                turn = dict(id=saved, status="completed", items=[
                    dict(type="agentMessage", id="reply", text="Saved message")])
                result = dict(data=[] if run == "same" and reloads == 1 else [turn],
                              nextCursor=None)
            elif method == "thread/readState/update":
                result = dict(readState=dict(revision="r4", firstUnread=None))
            elif method == "thread/read":
                result = {"thread": dict(row, status={"type": "idle"})}
            elif method == "model/list":
                result = {"data": [], "nextCursor": None}
            elif method == "thread/goal/get":
                result = {"goal": None}
            elif method == "remoteControl/status/read":
                result = {"status": "disabled"}
            elif method == "thread/queue/list":
                if run == "same" and not Path("checked-queue").exists():
                    Path("checked-queue").touch()
                    send(id=req["id"], error={"code": -32603, "message": "Try again"})
                    continue
                result = dict(data=[], nextCursor=None)
            elif method in ("thread/resume", "thread/start"):
                result = dict(thread=row, sandbox={"type": "readOnly"},
                              approvalPolicy="on-request",
                              approvalsReviewer=req["params"]["approvalsReviewer"])
            elif method == "turn/start":
                result = {"turn": {"id": f"turn-{run}"}}
            send(id=req["id"], result=result)
            if method == "turn/start" and run in ("initial", "same"):
                send(id=f"approval-{run}", method="item/commandExecution/requestApproval",
                     params=dict(threadId=thread, turnId=f"turn-{run}", itemId="example",
                                 kind="humanCommand", command="echo fixture", cwd=os.getcwd()))


@contextmanager
def process(args, **options):
    with subprocess.Popen(args, **options) as child:
        try:
            yield child
        finally:
            child.terminate()
            try:
                child.wait(timeout=4)
            except subprocess.TimeoutExpired:
                child.kill()


def exercise(app, screen, home, mock):
    from Xlib import X, XK
    from Xlib.error import BadDrawable, BadWindow
    from Xlib.ext import xtest

    def window():
        for w in screen.screen().root.query_tree().children:
            try:
                if w.get_attributes().map_state == X.IsViewable and w.get_geometry().width > 500:
                    return w
            except (BadDrawable, BadWindow):
                continue

    def panel_visible(background):
        # A full-width rendered panel on the 24-bit Xvfb display. The area
        # threshold excludes small icons and sidebar badges of the same color.
        size = main.get_geometry()
        frame = main.get_image(0, 0, size.width, size.height, X.ZPixmap, 0xffffffff)
        return frame.data.count(bytes.fromhex(background)[::-1]) > 13000

    banner, approval = "382617", "0b2d1d"

    def key(name, *modifiers):
        def event(kind, symbol):
            code = screen.keysym_to_keycode(XK.string_to_keysym(symbol))
            xtest.fake_input(screen, kind, code)
        for mod in modifiers:
            event(X.KeyPress, mod)
        event(X.KeyPress, name)
        event(X.KeyRelease, name)
        for mod in reversed(modifiers):
            event(X.KeyRelease, mod)
        screen.sync()
        time.sleep(0.16 if modifiers or name == "Return" else 0.03)

    def requests():
        if app.poll() is not None:
            raise AssertionError(f"Client exited with {app.returncode}")
        file = home / f"requests-{run}"
        if not file.exists():
            return []
        return [json.loads(line) for line in file.read_text().splitlines() if line.endswith("}")]

    def seen(method):
        return [r.get("params") for r in requests() if r.get("method") == method]

    def reload_messages(attempt):
        # Click the interrupted chat's Reload messages button at 850 × 565.
        xtest.fake_input(screen, X.MotionNotify, x=695, y=68)
        for event in (X.ButtonPress, X.ButtonRelease):
            xtest.fake_input(screen, event, 1)
        screen.sync()
        wait(lambda: len(seen("thread/turns/list")) == attempt, "Reload messages")
        time.sleep(0.35)

    # Start with a genuinely absent executable. Install the local fixture
    # after the first launch attempt, leaving the same GTK window in place.
    main = wait(window, "GTK window")
    main.configure(width=850, height=565)
    main.set_input_focus(X.RevertToParent, X.CurrentTime)
    screen.sync()
    wait(lambda: panel_visible(banner), "missing executable notice")
    command = shlex.join([sys.executable, str(Path(__file__).resolve()), "--mock"])
    mock.write_text(f"#!/bin/sh\nexec {command}\n")
    mock.chmod(0o700)

    for run, text, draft in [
        ("loading", None, None),
        ("initial", "first", "kept"),
        ("failed", None, None),
        ("malformed", None, None),
        ("pending", None, None),
        ("same", "kept", "privatedraft"),
        ("switched", "fresh", ""),
    ]:
        (home / "attempt").write_text(run)
        key("l", "Control_L", "Shift_L")
        wait(lambda: seen("account/read"), f"{run} account check")
        key("Return")  # no sending while the identity is unknown
        key("l", "Control_L", "Shift_L")  # only one in-flight reconnect
        (home / f"confirm-{run}").touch()
        if run in ("failed", "malformed", "pending"):
            time.sleep(0.5)
            assert panel_visible(banner)
            assert not seen("thread/list") and not seen("thread/resume") and not seen("thread/start")
            assert not seen("turn/start") and not seen("turn/steer")
            continue
        wait(lambda: seen("thread/list") and seen("account/rateLimits/read"),
             f"history and usage after {run} account confirmation")
        time.sleep(0.4)
        assert len(seen("initialize")) == 1
        assert not panel_visible(approval)
        assert panel_visible(banner) == (run in ("initial", "same"))
        assert not seen("thread/start") and not seen("thread/resume")
        assert not seen("turn/start") and not seen("turn/steer")
        receipt = "thread/readState/update"
        assert not seen(receipt), "reconnect must not acknowledge unseen history"
        if run == "loading":
            key("k", "Control_L")
            for _ in range(6):  # Recent filter, history menu, archive, refresh, search messages, first row
                key("Tab")
            key("Return")
            wait(lambda: seen("thread/turns/list"), "opening unread history")
            wait(lambda: panel_visible(banner), "disconnect during load")
            continue
        if run == "initial":
            reload_messages(1)
            wait(lambda: not panel_visible(banner), "saved history")
            assert not seen(receipt), "newer revision arrived during reload"
            key("n", "Control_L")
        if run == "same":
            reload_messages(1)
            # Returning focus triggers a fresh read check. An empty reload
            # must leave the interrupted result unread even on focus changes.
            screen.screen().root.set_input_focus(X.RevertToParent, X.CurrentTime)
            screen.sync()
            time.sleep(0.1)
            main.set_input_focus(X.RevertToParent, X.CurrentTime)
            screen.sync()
            time.sleep(0.15)
            assert panel_visible(banner) and not seen(receipt), "empty reload"
            reload_messages(2)
            wait(lambda: not panel_visible(banner), "saved turns after retry")
            wait(lambda: seen(receipt), "acknowledging the reloaded revision")
            assert seen(receipt) == [dict(threadId="chat-one", expectedRevision="r3",
                                          operation=dict(type="read"))]
            assert not seen("turn/start") and not seen("thread/resume")
        if run != "same":
            for char in text:
                key(char)
        else:
            # A failed queue read must not resume a saved thread. A retry
            # must send exactly the original draft once the queue is clear.
            key("Return")
            wait(lambda: seen("thread/queue/list"), "checking saved follow-ups")
            time.sleep(0.35)
            assert seen("thread/queue/list") == [dict(threadId="chat-one", limit=1)]
            assert not seen("thread/resume") and not seen("turn/start")
        key("Return")
        wait(lambda: seen("turn/start"), f"explicit send ({run})")
        if draft:
            wait(lambda: panel_visible(approval), "pending approval in GTK")
            for char in draft:
                key(char)
            (home / f"drop-{run}").touch()
            wait((home / f"gone-{run}").exists, "backend exit")
            wait(lambda: not panel_visible(approval) and panel_visible(banner),
                 "stale approval removal and disconnect notice")

        assert len(seen("thread/start")) == (0 if run == "same" else 1)
        assert [p["threadId"] for p in seen("thread/resume")] == (["chat-one"] if run == "same" else [])
        assert [(p["threadId"], p["input"][0]["text"]) for p in seen("turn/start")] == [
            ("chat-two" if run == "switched" else "chat-one", text)]
        assert not seen("turn/steer") and not seen("turn/interrupt")
        assert not any(str(req.get("id")).startswith("approval-") for req in requests())
        if run == "switched":
            assert "chat-one" not in json.dumps(requests())
            assert "privatedraft" not in json.dumps(requests())


@contextmanager
def isolated_screen(home):
    from Xlib import display

    xvfb = shutil.which(os.environ.get("XVFB", "Xvfb"))
    if not xvfb:
        raise SystemExit("Install Xvfb or set XVFB to its executable.")
    auth = home / "Xauthority"
    fields = (socket.gethostname().encode(), b"", b"MIT-MAGIC-COOKIE-1", secrets.token_bytes(16))
    auth.write_bytes(struct.pack(">H", 256) + b"".join(struct.pack(">H", len(v)) + v for v in fields))
    auth.chmod(0o600)
    mock = home / "mock-codex"
    env = dict(HOME=str(home), CODEX_HOME=str(home), CODEX_NATIVE_BIN=str(mock),
               PATH=os.defpath, LANG="C.UTF-8", XAUTHORITY=str(auth), GTK_A11Y="none",
               GDK_BACKEND="x11", GSK_RENDERER="cairo", GSETTINGS_BACKEND="memory",
               DBUS_SESSION_BUS_ADDRESS=f"unix:path={home}/bus")
    for kind in ("CONFIG_HOME", "CACHE_HOME", "STATE_HOME", "DATA_HOME", "RUNTIME_DIR"):
        path = home / kind
        path.mkdir(mode=0o700)
        env["XDG_" + kind] = str(path)
    config = home / "CONFIG_HOME/codex-native"
    config.mkdir()
    (config / "updates.json").write_text('{"automatic":false}')
    with process([Path(xvfb).resolve(), "-displayfd", "1", "-nolisten", "tcp", "-auth", str(auth),
                  "-noreset", "-screen", "0", "1280x820x24"],
                 cwd=home, env=env, stdout=subprocess.PIPE) as server:
        if not select.select([server.stdout], [], [], 10)[0]:
            raise RuntimeError("Xvfb failed to initialize")
        env["DISPLAY"] = f":{int(server.stdout.readline())}"
        os.environ["XAUTHORITY"] = str(auth)
        screen = display.Display(env["DISPLAY"])
        try:
            yield screen, env
        finally:
            screen.close()


def run_test(binary, home, scenario=exercise):
    with isolated_screen(home) as (screen, env):
        with process([binary], cwd=home, env=env) as app:
            scenario(app, screen, home, home / "mock-codex")


if __name__ == "__main__":
    if len(sys.argv) != 2 or not __debug__:
        raise SystemExit("Usage: python3 tests/reconnect.py PATH_TO_BINARY")
    if sys.argv[1] == "--mock":
        backend()
    else:
        with tempfile.TemporaryDirectory(prefix="native-reconnect-") as tmp:
            run_test(Path(sys.argv[1]).resolve(strict=True), Path(tmp))
        print("PASS backend startup, reconnect, unread revisions, drafts, approvals and account switch")
