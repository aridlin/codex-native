"""Private Secret Service for synthetic, loopback-only plan renewal tests."""
import json
import subprocess
import time
from contextlib import contextmanager
from pathlib import Path

from reconnect import process, wait


@contextmanager
def temporary_keyring(home, env):
    assert home.parent == Path("/tmp") and not Path("/home").exists()
    address = env["DBUS_SESSION_BUS_ADDRESS"]
    assert address == f"unix:path={home}/bus"
    with process(["dbus-daemon", "--session", "--nofork", "--address=" + address],
                 env=env, stderr=subprocess.DEVNULL) as bus:
        wait(lambda: (home / "bus").exists(), "disposable bus")
        with process(["gnome-keyring-daemon", "--foreground", "--components=secrets", "--unlock"],
                     env=env, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL) as daemon:
            daemon.stdin.write(b"synthetic-only")
            daemon.stdin.close()
            time.sleep(0.6)
            assert bus.poll() is None and daemon.poll() is None
            yield


def registration(home):
    path = home / "CONFIG_HOME/codex-native/chat-plan/registrations.json"
    raw = path.read_text()
    assert all(v not in raw for v in ("synthetic-person", "test-renew", "replacement", "rotated", "renewed"))
    return json.loads(raw)["accounts"][0]


def check_removed(home, env):
    wait(lambda: "slot" not in registration(home), "saved login removed")
    # Discard stdout. Only the presence of the disposable item is relevant.
    result = subprocess.run(["secret-tool", "lookup", "application", "io.github.aridlin.CodexNative",
                             "purpose", "chat-plan-v1"], env=env, stdout=subprocess.DEVNULL, timeout=5)
    assert result.returncode == 1
