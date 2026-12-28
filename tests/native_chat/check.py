"""Drive the real GTK client with XTEST in an isolated loopback namespace."""

import fcntl
import json
from contextlib import nullcontext
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

from Xlib import X, XK, error
from Xlib.ext import xtest

from provider import serve

SAVE_CASES = {"save-plan", "files-plan", "model-plan", "profile-plan"}
KEY_CASES = {"key-auto", "keyring", "key-expiry", "key-forget"}
TIMED = {"active-plan", "idle-plan"}
PLAN_CASES = SAVE_CASES | KEY_CASES | TIMED | {"key-first", "resume-plan", "plan", "stop-plan", "drop-plan", "nonce", "audience", "expired", "issuer", "signature", "permission"}

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from reconnect import isolated_screen, process, wait


def install_standins(home, env):
    env.update(GIO_USE_VFS="local", XDG_DATA_DIRS="/usr/share",
               XDG_CONFIG_DIRS=str(home / "CONFIG_HOME"), NO_AT_BRIDGE="1")
    desktop = home / "DATA_HOME/applications"
    desktop.mkdir()
    (desktop / "fixture.desktop").write_text(
        "[Desktop Entry]\nType=Application\nName=Local test\n"
        "Exec=/usr/bin/python3 -B /fixture/tests/native_chat/standins.py login %u\n"
        "Terminal=false\nNoDisplay=true\nMimeType=x-scheme-handler/http;\n"
    )
    (home / "CONFIG_HOME/mimeapps.list").write_text(
        "[Default Applications]\nx-scheme-handler/http=fixture.desktop;\n"
    )
    if Path("/fonts").exists():
        shutil.copytree("/fonts", home / "DATA_HOME/fonts")
    subprocess.run(["update-desktop-database", desktop], env=env, check=True)
    mime = subprocess.check_output(["gio", "mime", "x-scheme-handler/http"], env=env, text=True)
    assert "fixture.desktop" in mime.splitlines()[0]
    mock = home / "mock-codex"
    mock.write_text("#!/bin/sh\nexec /usr/bin/python3 -B /fixture/tests/native_chat/standins.py backend\n")
    mock.chmod(0o700)


def exercise(app, screen, home, service, stop, env):
    root = screen.screen().root
    ctrl = ("Control_L",)

    def window(dialog=False):
        for w in root.query_tree().children:
            try:
                g = w.get_geometry()
                if w.get_attributes().map_state != X.IsViewable or g.width < 280 or g.height < 90:
                    continue
                if (w.id != main.id) if dialog else (w.get_wm_name() == "Codex Native"):
                    return w
            except (error.BadWindow, error.BadDrawable):
                continue

    def focus(w):
        w.configure(stack_mode=X.Above)
        w.set_input_focus(X.RevertToParent, X.CurrentTime)
        screen.sync()
        time.sleep(0.15)

    def key(name, mods=()):
        def event(kind, sym):
            xtest.fake_input(screen, kind, screen.keysym_to_keycode(XK.string_to_keysym(sym)))
        for mod in mods:
            event(X.KeyPress, mod)
        event(X.KeyPress, name)
        event(X.KeyRelease, name)
        for mod in reversed(mods):
            event(X.KeyRelease, mod)
        screen.sync()
        time.sleep(0.27 if mods or name == "Return" else 0.024)

    def type_text(text):
        for char in text:
            key("space" if char == " " else char)

    def click(x, y, w=None):
        target = w or main
        focus(target)
        point = root.translate_coords(target, x, y)
        xtest.fake_input(screen, X.MotionNotify, x=point.x, y=point.y)
        screen.sync()
        time.sleep(0.06)
        for kind in (X.ButtonPress, X.ButtonRelease):
            xtest.fake_input(screen, kind, 1)
        screen.sync()
        time.sleep(0.3)

    def expect_text(x, y, expected, copy_button=False, target=None):
        # Disown old copies before every assertion. A stale selection must never pass.
        w = root.create_window(0, 0, 1, 1, 0, X.CopyFromParent)
        clip = screen.intern_atom("CLIPBOARD")
        prop = screen.intern_atom("TEST_SELECTION")
        utf = screen.intern_atom("UTF8_STRING")
        w.set_selection_owner(clip, X.CurrentTime)
        screen.sync()
        click(x, y, target)
        if not copy_button:
            key("a", ctrl)
            key("c", ctrl)
        w.convert_selection(clip, utf, prop, X.CurrentTime)
        screen.sync()
        wait(lambda: w.get_full_property(prop, utf) is not None, f"GTK text at {x},{y}", 3)
        actual = w.get_full_property(prop, utf).value.decode()
        w.destroy()
        assert actual == expected, (expected, actual)
        if not copy_button:
            key("End")

    def until(event, count=1):
        def received():
            assert app.poll() is None and not service.failures, service.failures
            return service.events.count(event) >= count
        wait(received, event)
        time.sleep(0.55)

    def send(chat, interrupt=False):
        prompt, partial, _ = service.cases[chat]
        y = 157 if chat == "spring" else 269
        type_text(prompt)
        key("Return")
        until("partial " + chat)
        expect_text(60, y, partial)
        if interrupt:
            key("t", ctrl)
            time.sleep(0.6)
            type_text("second draft")
            key("Tab", ctrl + ("Shift_L",))
            time.sleep(0.6)
            expect_text(60, y + 34, partial)
            click(777, 519)  # Stop before the fixture sends the final text.
        assert "final " + chat not in service.events
        service.gate(chat).set()
        until("final " + chat)
        if interrupt:
            y = 382 if chat == "spring" else 519
            expect_text(128, y, prompt)
            key("Tab", ctrl)
            time.sleep(0.6)
            expect_text(128, 379, "second draft")
            key("Tab", ctrl + ("Shift_L",))
            time.sleep(0.6)
            expect_text(128, y, prompt)
        else:
            time.sleep(8.5)  # Let the completion banner slide away.

    def backend_calls():
        path = home / "codex.log"
        return path.read_text().splitlines() if path.exists() else []

    wait(lambda: "thread/list" in backend_calls(), "synthetic backend", 35)
    main = wait(window, "native application")
    main.configure(x=24, y=34, width=850, height=565)
    focus(main)
    time.sleep(0.9)
    click(177, 253)  # ChatGPT
    time.sleep(0.5)
    if stop in PLAN_CASES:
        service.scenario = stop

        def sign_in():
            click(657, 318)
            dialog = wait(lambda: window(True), "plan consent")
            size = dialog.get_geometry()
            if stop in SAVE_CASES | TIMED or stop == "drop-plan":
                click(29, 218, dialog)
            if stop == "key-first":
                click(29, 256, dialog)
            if stop == "key-forget":
                click(155, size.height - 35, dialog)
                return
            click(size.width - 85, size.height - 35, dialog)

        if stop in KEY_CASES or stop == "key-first":
            from private_keyring import registration, check_removed
            if stop == "key-first":
                sign_in()
                until("models")
                welcome = wait(lambda: window(True), "plan notice")
                focus(welcome)
                key("Return")
                assert registration(home)["slot"] and not registration(home)["save"]
                return
            if stop == "key-auto":
                until("models", 2)
                assert service.events.count("authorize") == 1 and not window(True)
                assert service.events.count("refresh") == 2 and not service.history
                click(796, 318)
                until("revoked")
                check_removed(home, env)
                return
            if stop == "key-expiry":
                until("expired")
                check_removed(home, env)
                return
            slot = registration(home)["slot"]
            if stop == "keyring":
                until("outage")
                # Hold the same directory lease as a second window.
                lock, = (home / "CONFIG_HOME/codex-native/chat-plan/locks").iterdir()
                fd = os.open(lock, os.O_DIRECTORY)
                try:
                    fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    sign_in()
                    time.sleep(0.7)
                    assert service.events.count("refresh") == 1 and not service.failures
                finally:
                    os.close(fd)
            if stop == "key-forget":
                sign_in()
            if stop == "keyring":
                assert registration(home)["slot"] == slot
                sign_in()
                until("models", 2)
                assert service.events.count("refresh") == 2
                assert not window(True) and registration(home)["slot"] == slot
                click(796, 318)
            until("expired" if stop == "key-expiry" else "revoked")
            check_removed(home, env)
            assert service.events.count("authorize") == 1 and not service.history and not service.failures
            return
        sign_in()
        def files():
            return list((home / "STATE_HOME/codex-native/chat-plan").glob("*/*.json"))

        def change_profile(enable):
            click(390, 318)
            dialog = wait(lambda: window(True), "profile editor")
            click(107, 179, dialog)
            if enable:
                type_text("i like owls")
            else:
                expect_text(107, 179, "i like owls", target=dialog)
            click(28, 315, dialog)
            click(28, 354, dialog)
            click(350, 55, dialog)
            click(110, 160, dialog)
            key("a", ctrl)
            if enable:
                type_text("keep it simple")
            else:
                key("BackSpace")
            click(320, dialog.get_geometry().height - 34, dialog)
            wait(lambda: not window(True), "profile applied")
            paths = list((home / "CONFIG_HOME/codex-native/chat-plan/profiles").glob("*/profile.json"))
            if enable:
                path, = paths
                assert path.stat().st_mode & 0o077 == 0
                assert json.loads(path.read_text())["notes"] == {
                    "memory": "i like owls", "enabled": True, "instructions": "keep it simple"}
            else:
                assert not paths

        def change_default(custom):
            click(524, 318)
            dialog = wait(lambda: window(True), "model picker")
            click(200, 61, dialog)
            key("End" if custom else "Home")
            key("Return")
            if custom:
                click(200, 133, dialog)
                key("End")
                key("Return")
            click(330, dialog.get_geometry().height - 37, dialog)
            path = home / "CONFIG_HOME/codex-native/chat-plan/registrations.json"
            expected = {"model": "fast", "effort": "high"} if custom else {"model": "test"}
            wait(lambda: json.loads(path.read_text())["accounts"][0].get("preferred") == expected,
                 "default for this registration")
            assert "which trees" not in path.read_text()

        if stop == "resume-plan":
            until("models", 2)
            if service.profile:
                change_profile(False)
            if service.custom_model:
                # The saved conversation must keep its own choice.
                change_default(False)
            assert not window(True) and service.events.count("partial spring") == 1
            focus(main)
            key("b", ctrl)
            click(86, 212)
            time.sleep(0.6)
            expect_text(72, 208 if service.with_files else 188, service.cases["spring"][2], copy_button=True)
            click(106, 528)
            type_text(service.cases["alpha"][0])
            expect_text(106, 528, service.cases["alpha"][0])
            key("Return")
            until("partial alpha")
            service.gate("alpha").set()
            until("final alpha")
            assert len(files()) == 1 and service.cases["alpha"][2] in files()[0].read_text()
            time.sleep(8.5)
            click(106, 528)
            type_text("keep this draft")
            click(656, 68)
            dialog = wait(lambda: window(True), "delete confirmation")
            size = dialog.get_geometry()
            click(3 * size.width // 4, size.height - 20, dialog)
            time.sleep(0.6)
            assert not files()
            expect_text(112, 362, "keep this draft")
            assert not service.failures and len(service.history) == 4
            return
        until("keys")
        if stop not in SAVE_CASES | TIMED | {"plan", "stop-plan", "drop-plan"}:
            time.sleep(0.7)
            assert service.events == ["authorize", "token", "keys"] and not service.failures
            return
        until("models")
        welcome = wait(lambda: window(True), "plan notice")
        focus(welcome)
        key("Return")
        if stop == "profile-plan":
            service.profile = True
            change_profile(True)
        if stop == "model-plan":
            service.custom_model = True
            change_default(True)
        click(133, 363)
        type_text(service.cases["spring"][0])
        if stop == "files-plan":
            paths = []
            for name, raw in service.files.items():
                paths.append(home / name)
                paths[-1].write_bytes(raw)
            with process(["python3", "-B", "file_clipboard.py", *paths],
                         env=env, stdout=subprocess.PIPE) as clip:
                assert clip.stdout.readline().strip() == b"ready"
                time.sleep(0.65)
                focus(main)
                key("v", ctrl)
                time.sleep(1.2)
        key("Return")
        until("partial spring")
        if stop != "files-plan":
            expect_text(60, 157, service.cases["spring"][1])
        assert not files()
        if stop == "stop-plan":
            click(775, 518)
        service.gate("spring").set()
        if stop in TIMED:
            event = "final spring" if stop == "active-plan" else "idle"
            wait(lambda: event in service.events or service.failures, event, 150)
            assert not service.failures
            if stop == "active-plan":
                wait(lambda: len(files()) == 1, "long stream completed")
                saved = json.loads(files()[0].read_text())["messages"]
                assert saved[1]["text"] == service.cases["spring"][2]
                return
        if stop in {"drop-plan", "stop-plan", "idle-plan"}:
            interrupted = stop == "drop-plan"
            if stop != "idle-plan":
                until("interrupted" if interrupted else "final spring")
            assert not files()
            expect_text(115, 361, service.cases["spring"][0])
            click(126, 398)
            dialog = wait(lambda: window(True), "partial reply")
            size = dialog.get_geometry()
            expected = service.cases["spring"][1] + (service.tail if interrupted else "")
            expect_text(size.width - 92, size.height - 34, expected, True, dialog)
            click(46, size.height - 34, dialog)
            assert not window(True) and not files() and service.events.count("partial spring") == 1
            if stop == "idle-plan":
                assert "final spring" not in service.events and not service.failures
                service.gate("keep-open").set()
                return
            if interrupted:
                # The original prompt must still be editable. Retry exactly once by hand.
                expect_text(115, 361, service.cases["spring"][0])
                key("Return")
                until("final spring")
                assert service.events.count("partial spring") == 2 and not service.failures
                assert len(files()) == 1 and service.tail not in files()[0].read_text()
                saved = json.loads(files()[0].read_text())["messages"]
                assert [line["text"] for line in saved] == [service.cases["spring"][i] for i in (0, 2)]
                return
        until("final spring")
        if stop in SAVE_CASES:
            wait(lambda: len(files()) == 1, "one saved conversation", 4)
            assert files()[0].stat().st_mode & 0o077 == 0
            raw = files()[0].read_text()
            assert "Willows thrive" in raw and "which trees" in raw
            assert "i like owls" not in raw and "keep it simple" not in raw
            if stop == "model-plan":
                assert json.loads(raw)["model"] == "fast" and json.loads(raw)["effort"] == "high"
            if stop == "files-plan":
                assert json.loads(raw)["messages"][0]["files"] == list(service.files)
                assert all(x not in raw for x in (str(home), "base64", "Synthetic notes", "%PDF-"))
                for path in paths:
                    path.unlink()
            assert all(v not in raw for v in ("replacement", "test-renew", "synthetic-person", "renewed", "issued_fixture_1"))
            return
        assert not files()
        if stop == "stop-plan":
            expect_text(115, 361, service.cases["spring"][0])
            click(797, 318)
        else:
            time.sleep(8.5)
            click(110, 514)
            type_text(service.cases["alpha"][0])
            expect_text(106, 528, service.cases["alpha"][0])
            key("Return")
            until("partial alpha")
            service.gate("alpha").set()
            until("final alpha")
            time.sleep(8.5)
            expect_text(72, 299, service.cases["alpha"][2], copy_button=True)
            click(800, 68)
        until("revoked")
        path = home / "CONFIG_HOME/codex-native/chat-plan/registrations.json"
        assert path.stat().st_mode & 0o077 == 0
        assert all(v not in path.read_text() for v in ("replacement", "test-renew", "synthetic-person", "renewed", "which trees"))
        assert service.events.count("refresh") == 1
        if stop == "stop-plan":
            sign_in()
            until("models", 2)
            assert not window(True)
        assert not service.failures
        assert not set(backend_calls()) & {"turn/start", "thread/start"}
        return
    for confirm in (False, True):
        click(738, 322)  # Connect
        consent = wait(lambda: window(True), "login confirmation")
        assert not service.events
        click(3 * consent.get_geometry().width // 4 if confirm else 140,
              consent.get_geometry().height - 17, consent)
    until("history")
    focus(main)
    if stop == "spring":
        click(112, 365)
        send("spring", interrupt=True)
    else:
        if not stop:
            click(112, 365)
            send("spring")
            expect_text(77, 186, service.cases["spring"][2], copy_button=True)
            click(710, 68)  # Fetch the server-assigned conversation ID.
            until("open spring")
        key("b", ctrl)
        time.sleep(0.55)
        click(108, 205 if stop else 241)  # Meadow survey
        until("open alpha")
        original = "The team saw two herons by the pond and a crane in the reeds."
        expect_text(79, 186, original, copy_button=True)
        click(122, 531)
        send("alpha", interrupt=bool(stop))
    if not stop:
        final = service.cases["alpha"][2]
        expect_text(75, 298, final, copy_button=True)
        click(710, 68)
        until("open alpha", 2)
        events = service.events.copy()
        click(640, 68)  # Go offline
        expect_text(74, 186, original, copy_button=True)
        expect_text(74, 298, final, copy_button=True)
        click(110, 514)
        type_text("save my notes")
        key("Return")
        expect_text(110, 514, "save my notes")
        click(770, 515)
        click(801, 68)  # Clear session copies.
        assert not window(True) and service.events == events

    assert not service.failures, service.failures
    assert not set(backend_calls()) & {"thread/start", "turn/start", "turn/steer", "thread/resume"}
    assert service.prompts == ([stop] if stop else ["spring", "alpha"])
    assert service.events.count("authorize") == service.events.count("token") == 1
    assert (home / "callback.log").read_text() == "done\n"


def monitor(done, names):
    while not done.wait(0.05):
        for comm in Path("/proc").glob("[0-9]*/comm"):
            try:
                names.add(comm.read_text().strip().lower())
            except OSError:
                pass


def run(stop):
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="native-chat-") as directory:
        home = Path(directory)
        provider = serve
        if stop in PLAN_CASES:
            from plan_provider import serve as provider
        with isolated_screen(home) as (screen, env), provider() as service:
            install_standins(home, env)
            scenarios = (stop, "resume-plan") if stop in SAVE_CASES else (stop,)
            keyring = nullcontext()
            if stop in KEY_CASES:
                from private_keyring import temporary_keyring
                keyring = temporary_keyring(home, env)
                scenarios = ("key-first", stop)
            if stop in TIMED or stop == "drop-plan":
                env["G_DEBUG"] = "fatal-criticals"
            with keyring:
                for scenario in scenarios:
                    if scenario in KEY_CASES:
                        service.scenario = scenario
                        if scenario == "key-forget":
                            config = home / "CONFIG_HOME/codex-native/chat-plan/registrations.json"
                            config.write_text(json.dumps({**json.loads(config.read_text()), "auto_slot": ""}))
                    with process(["/fixture/app"], env=env, cwd=home) as app:
                        exercise(app, screen, home, service, scenario, env)
        print("PASS", stop or "login, stream, refresh, offline")


if __name__ == "__main__":
    if not __debug__ or os.geteuid() == 0 or Path("/home").exists():
        raise SystemExit("Use the disposable test launcher.")
    signal.alarm(360)
    interfaces = Path("/proc/net/dev").read_text().splitlines()[2:]
    assert [line.split(":")[0].strip() for line in interfaces] == ["lo"]
    done, names = threading.Event(), set()
    watcher = threading.Thread(target=monitor, args=(done, names), daemon=True)
    watcher.start()
    try:
        for case in sys.argv[1:] or ["full", "spring", "alpha"]:
            assert case not in {"resume-plan", "key-first"} and case in PLAN_CASES | {"full", "spring", "alpha"}
            run(None if case == "full" else case)
    finally:
        done.set()
        watcher.join()
    assert not any(n.startswith(("chrom", "firefox", "node", "webkit", "electron")) for n in names)
