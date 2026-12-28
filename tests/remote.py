"""Reproduce an interrupted Remote startup and a late backend reply on Xvfb."""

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

    def status(state):
        return dict(status=state, installationId="demo", serverName="Atlas",
                    environmentId="example" if state == "connected" else None)

    state = "disabled"
    lost = None
    with open("requests", "w", buffering=1) as log:
        for line in sys.stdin:
            request = json.loads(line)
            method = request.get("method")
            if not method or "id" not in request:
                continue
            rpc = request["id"]
            print(method, file=log)
            result = {}
            if method == "account/read":
                result = dict(account=dict(type="chatgpt", planType="pro"), userId="one",
                              workspaceRouting=dict(chatgptAccountId="example"))
            elif method in ("thread/list", "model/list"):
                result = dict(data=[])
            elif method == "remoteControl/status/read":
                result = status(state)
            elif method == "remoteControl/enable":
                assert request["params"] == {"ephemeral": True}
                if lost is None:
                    lost = rpc
                    continue
                state = "connected"
                send(id=rpc, result=status(state))
                # The first response finally arrives, after a successful retry.
                send(id=lost, result=status("errored"))
                continue
            elif method == "remoteControl/disable":
                assert request["params"] == {"ephemeral": True}
                state = "disabled"
                # A status event must not cause another attempt before the reply.
                send(method="remoteControl/status/changed", params=status(state))
                result = status(state)
            elif method == "remoteControl/pairing/start":
                assert request["params"] == {"manualCode": True}
                result = dict(environmentId="example", pairingCode="example-qr",
                              manualPairingCode="DEMO-1234", expiresAt=int(time.time()) + 60)
            elif method == "remoteControl/pairing/status":
                assert request["params"] == {"pairingCode": "example-qr"}
                result = dict(claimed=True)
            send(id=rpc, result=result)


def exercise(app, screen, home, _mock):
    from Xlib import X
    from Xlib.error import BadWindow
    from Xlib.ext import xtest

    def count(method):
        assert app.poll() is None
        log = home / "requests"
        return log.read_text().splitlines().count(method) if log.exists() else 0

    def panel():
        for window in screen.screen().root.query_tree().children:
            try:
                if window.get_attributes().map_state == X.IsViewable and window.get_wm_name() == "Codex Remote":
                    return window
            except BadWindow:
                pass

    def click(x, y):
        xtest.fake_input(screen, X.MotionNotify, x=x, y=y)
        screen.sync()
        time.sleep(0.05)
        for event in (X.ButtonPress, X.ButtonRelease):
            xtest.fake_input(screen, event, 1)
        screen.sync()
        time.sleep(0.25)

    wait(lambda: count("remoteControl/status/read"), "first status")
    time.sleep(0.4)
    click(892, 23)
    window = wait(panel, "Remote panel")
    wait(lambda: count("remoteControl/status/read") == 2, "visible panel")
    time.sleep(0.2)
    initial = window.get_geometry().height
    click(60, 68)
    enable = "remoteControl/enable"
    disable = "remoteControl/disable"
    wait(lambda: count(enable), "switch on")
    pref = next((home / "CONFIG_HOME/codex-native/remote").glob("*.json"))
    assert json.loads(pref.read_text()) is True
    wait(lambda: window.get_geometry().height > initial + 12, "Remote timeout", timeout=17)
    # Wait for the newly mapped buttons to receive their allocation, too.
    time.sleep(0.45)
    assert count(enable) == 1 and not count(disable)
    for method in (enable, "remoteControl/pairing/status"):
        size = window.get_geometry()
        assert size.height <= 565
        click(size.width - 70, size.height - 36)
        expected = 2 if method == enable else 1
        wait(lambda: count(method) == expected, method)
        time.sleep(0.35)
    assert count(disable) == 1 and count(enable) == 2
    assert json.loads(pref.read_text()) is True
    click(60, 68)
    wait(lambda: count(disable) == 2, "switch off")
    assert json.loads(pref.read_text()) is False
    assert not count("turn/start")


if __name__ == "__main__":
    if len(sys.argv) != 2 or not __debug__:
        raise SystemExit("Usage: python3 tests/remote.py PATH_TO_BINARY")
    if sys.argv[1] == "--mock":
        backend()
    else:
        with tempfile.TemporaryDirectory(prefix="native-remote-") as tmp:
            home = Path(tmp)
            mock = home / "mock-codex"
            command = shlex.join([sys.executable, "-B", str(Path(__file__).resolve()), "--mock"])
            mock.write_text(f"#!/bin/sh\nexec {command}\n")
            mock.chmod(0o700)
            run_test(Path(sys.argv[1]).resolve(strict=True), home, exercise)
        print("PASS Remote timeout, saved setting, retry, late reply, pairing and shutdown")
