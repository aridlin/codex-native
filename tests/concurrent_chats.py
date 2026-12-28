"""Private GTK/X11 regression test. See tests/README.md for prerequisites."""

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


def backend():
    """Stand in for codex app-server --stdio. Tests advance on wire events."""
    def send(**message):
        print(json.dumps(message), flush=True)

    def complete(thread, turn, status):
        send(method="turn/completed", params=dict(
            threadId=thread, turn=dict(id=turn, status=status)))

    new_ids = iter(("alpha", "beta"))
    goal = None
    source = dict(id="limited", name="Budget fixture", cwd=os.getcwd(), updatedAt=3)
    rows = [source, dict(id="gamma", name="Goal fixture", cwd=os.getcwd(), updatedAt=2)]
    checks = iter(("active", "idle"))
    with open("requests.jsonl", "a", buffering=1) as log:
        for line in sys.stdin:
            log.write(line)
            req = json.loads(line)
            method, p = req.get("method"), req.get("params")
            if not method or "id" not in req:
                continue
            result = {}
            if method == "account/read":
                result = {"account": None, "requiresOpenaiAuth": False}
            elif method == "threadSection/list":
                result = dict(data=[dict(id="design", name="Design")],
                              nextCursor=None if p.get("cursor") else "sections-next")
            elif method == "plugin/installed":
                result = dict(marketplaces=[], marketplaceLoadErrors=[])
            elif method == "model/list":
                model = dict(id="fixture", model="fixture", displayName="Local model",
                             defaultReasoningEffort="low",
                             supportedReasoningEfforts=[dict(reasoningEffort="low", description="Fast")])
                result = dict(data=[model], nextCursor=None)
            elif method == "thread/turns/list":
                result = {"data": [], "nextCursor": None}
            elif method == "thread/list" and "parentThreadId" in p:
                # Ignore the filter as an older backend might. The client
                # must still verify the source and parent of each row.
                result = {"data": [source], "nextCursor": None}
            elif method == "memory/status":
                result = dict(v2Ready=True, v2ConsolidatedThreads=1)
            elif method == "thread/list":
                result = {"data": rows}
            elif method == "mcpServerStatus/list":
                result = {"data": [dict(name="paper", tools={"read": {"name": "read"}})]}
                if "cursor" not in p:
                    result = {"data": [dict(name="offline", runtimeStatus="disabled", tools={})],
                              "nextCursor": "page-two"}
            elif method == "app/installed":
                result = {"apps": [dict(id="paper-demo", enabled=True, callable=True)]}
            elif method == "app/read":
                result = {"apps": [dict(id="paper-demo", name="Paper", toolSummaries=[])]}
            elif method == "thread/backgroundTerminals/list":
                result = {"data": [], "nextCursor": None}
            elif method == "fuzzyFileSearch":
                result = {"files": [dict(root=os.getcwd(), path="src/print.rs",
                                         file_name="print.rs", match_type="file", score=12)]}
            elif method == "skills/list":
                skill = dict(name="layout", description="Check the layout", enabled=True,
                             path=os.path.join(os.getcwd(), "layout", "SKILL.md"), scope="repo")
                result = {"data": [dict(cwd=os.getcwd(), skills=[skill], errors=[])]}
            elif method == "thread/read":
                result = {"thread": dict(source, status={"type": next(checks)})}
            elif method == "thread/fork":
                child = dict(source, id="branch", forkedFromId="limited", updatedAt=1,
                             ephemeral=False, status={"type": "idle"})
                rows.append(child)
                result = dict(thread=child, model="fixture", sandbox={"type": "readOnly"},
                              approvalPolicy="on-request", approvalsReviewer=p["approvalsReviewer"])
            elif method == "thread/name/set":
                rows[-1]["name"] = p["name"]
            elif method == "thread/queue/list":
                result = dict(data=[], nextCursor=None)
            elif method in ("thread/resume", "thread/start"):
                thread = p.get("threadId") or next(new_ids)
                result = dict(thread={"id": thread}, model="fixture",
                              sandbox={"type": "readOnly"}, approvalPolicy="on-request",
                              approvalsReviewer=p["approvalsReviewer"])
            elif method == "turn/start":
                turn = p["input"][0]["text"]
                result = {"turn": {"id": turn}}
            elif method == "turn/steer":
                result = {"turnId": p["expectedTurnId"]}
            elif method == "review/start":
                result = dict(reviewThreadId=p["threadId"], turn={"id": "review-root"})
            elif method == "thread/goal/set":
                assert p["threadId"] == "gamma"
                if goal is None:
                    goal = dict(threadId="gamma", objective=p["objective"], createdAt=1,
                                tokenBudget=p["tokenBudget"], tokensUsed=0, timeUsedSeconds=0)
                goal.update(status=p["status"], updatedAt=2)
                result = {"goal": goal}
            elif method == "remoteControl/status/read":
                result = {"status": "disabled"}
            send(id=req["id"], result=result)

            if method == "review/start":
                send(method="item/completed", params=dict(
                    threadId="branch", turnId="review-root",
                    item=dict(type="enteredReviewMode", id="enter", review="parser")))
                send(method="turn/started", params=dict(
                    threadId="branch", turn=dict(id="child", rootTurnId="review-root",
                                                 status="inProgress")))
                # This unrelated event must never redirect Stop.
                send(method="turn/started", params=dict(
                    threadId="branch", turn=dict(id="other", rootTurnId="somewhere-else",
                                                 status="inProgress")))
            elif method == "thread/goal/set":
                send(method="thread/goal/updated", params=dict(threadId="gamma", goal=goal))
                if goal["status"] == "active":
                    # The backend starts turns on its own. Simulate a limit
                    # crossing just as an automatic follow-up begins.
                    def started(t):
                        send(method="turn/started", params=dict(
                            threadId="gamma", turn=dict(id=t, status="inProgress")))
                    started("g1")
                    send(method="thread/tokenUsage/updated", params=dict(
                        threadId="gamma", turnId="g1",
                        tokenUsage={"total": {"totalTokens": 51}}))
                    complete("gamma", "g1", "completed")
                    started("g2")
            elif method == "turn/interrupt" and p["threadId"] == "branch":
                complete("branch", "review-root", "interrupted")
            elif method == "turn/interrupt":
                complete(p["threadId"], p["turnId"], "interrupted")
            elif method == "turn/start":
                if turn.startswith("snapshot"):
                    send(method="item/completed", params=dict(
                        threadId="branch", turnId=turn, item=dict(
                            type="agentMessage", id="links", text=(
                                "[Notes](notes.md) · [Local copy](notes.md) · "
                                "[Online](https://example.invalid/report.pdf)"))))
                    for n in range(12):
                        output = "glacierlight\nAll checks passed." if n == 11 else "OK"
                        item = dict(type="commandExecution", id=f"check-{n}", status="completed",
                                    command=f"example check {n}", exitCode=0, aggregatedOutput=output)
                        send(method="item/completed", params=dict(
                            threadId="branch", turnId=turn, item=item))
                    usage = dict(totalTokens=16, inputTokens=12, outputTokens=4,
                                 cachedInputTokens=5, reasoningOutputTokens=1)
                    send(method="thread/tokenUsage/updated", params=dict(
                        threadId="branch", turnId=turn,
                        tokenUsage=dict(last=usage, total=usage, modelContextWindow=8192)))
                    complete("branch", turn, "completed")
                elif turn == "first":
                    send(method="thread/tokenUsage/updated", params=dict(
                        threadId="limited", turnId="metered",
                        tokenUsage={"total": {"totalTokens": 50}}))
                elif turn == "second":
                    complete("alpha", "first", "completed")
                elif turn == "follow":
                    send(id="ask-alpha", method="item/tool/requestUserInput", params=dict(
                        threadId="alpha", turnId="follow", itemId="question", isBlocking=True,
                        questions=[dict(id="color", question="Choose a color")]))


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


def wait(check, description, timeout=8):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        value = check()
        if value:
            return value
        time.sleep(0.04)
    raise AssertionError(f"Timed out waiting for {description}")


def exercise(app, screen, home):
    from Xlib import X, XK
    from Xlib.ext import xtest

    start = 0

    def requests():
        if app.poll() is not None:
            raise AssertionError(f"Client exited with {app.returncode}")
        path = home / "requests.jsonl"
        if not path.exists():
            return []
        return [json.loads(s) for s in path.read_text().splitlines()[start:] if s.endswith("}")]

    def seen(method):
        return [r["params"] for r in requests() if r.get("method") == method]

    def expect(method, count):
        wait(lambda: len(seen(method)) >= count, f"{method} #{count}")
        time.sleep(0.2)  # let the reply and resulting GTK layout settle
        return seen(method)[count - 1]

    def key(name, modifier=None):
        def event(kind, symbol):
            code = screen.keysym_to_keycode(XK.string_to_keysym(symbol))
            xtest.fake_input(screen, kind, code)
        mods = modifier or ()
        if isinstance(mods, str):
            mods = (mods,)
        for key_name in mods:
            event(X.KeyPress, key_name)
        event(X.KeyPress, name)
        event(X.KeyRelease, name)
        for key_name in reversed(mods):
            event(X.KeyRelease, key_name)
        screen.sync()
        time.sleep(0.14 if modifier or name == "Return" else 0.02)

    def type_text(text):
        for char in text:
            key(char)

    def suggestion_selected():
        # The request can be logged before GTK processes the response.
        # Wait for the selected suggestion in the popover before accepting.
        from Xlib.error import BadDrawable, BadMatch, BadWindow
        for w in screen.screen().root.query_tree().children:
            try:
                if w.id == main.id or w.get_attributes().map_state != X.IsViewable:
                    continue
                size = w.get_geometry()
                if 150 <= size.width <= 800 and 30 <= size.height <= 500:
                    frame = w.get_image(0, 0, size.width, size.height, X.ZPixmap, 0xffffffff)
                    if frame.data.count(bytes.fromhex("76 ee 86")) > 900:
                        return True
            except (BadDrawable, BadMatch, BadWindow):
                continue
        return False

    def window(title=None):
        from Xlib.error import BadDrawable, BadWindow

        for w in screen.screen().root.query_tree().children:
            try:
                if w.get_attributes().map_state == X.IsViewable and (
                        w.get_wm_name() == title if title else w.get_geometry().width > 500):
                    return w
            except (BadWindow, BadDrawable):
                # The menu or dialog closed between QueryTree and the lookup.
                continue

    def open_source(thread="limited", count=1, search=""):
        key("k", "Control_L")
        if search:
            type_text(search)
            time.sleep(0.35)
        for _ in range(6):  # Recent filter, history menu, archive, refresh, search messages, first row
            key("Tab")
        key("Home")  # GTK can return focus to the previously opened branch
        key("Return")
        assert expect("thread/turns/list", count)["threadId"] == thread

    def dialog(command, title):
        key("slash")
        type_text(command)
        key("Return")
        win = wait(lambda: window(title), title)
        win.set_input_focus(X.RevertToParent, X.CurrentTime)
        size = win.get_geometry()
        if command == "fork":
            key("a", "Control_L")
            type_text("alternate")
            key("Return")
        else:
            assert size.width <= 850 and size.height <= 565
            if command == "mcp":
                assert expect("mcpServerStatus/list", 2)["cursor"] == "page-two"
            elif command == "resources":
                assert expect("mcpServerStatus/list", 4)["cursor"] == "page-two"
                assert not seen("mcpServer/resource/read")
            elif command == "usage":
                # Local profiles can see their limits without an account RPC.
                assert not seen("account/usage/read")
            elif command == "apps":
                assert expect("app/read", 1)["appIds"] == ["paper-demo"]
            elif command == "terminals":
                assert expect("thread/backgroundTerminals/list", 1)["threadId"] == "branch"
            elif command == "agents":
                wait(lambda: any("parentThreadId" in p for p in seen("thread/list")), "agent list")
                agent_filter = next(p for p in seen("thread/list") if "parentThreadId" in p)
                assert agent_filter["parentThreadId"] == "branch"
                assert agent_filter["sourceKinds"] == ["subAgentThreadSpawn"]
                assert agent_filter["currentAccountOnly"] and not agent_filter["archived"]
                assert len(seen("thread/turns/list")) == 2
            elif command == "memory":
                assert expect("memory/status", 1) == {}
                assert not seen("thread/memory/read") and not seen("thread/memoryMode/set")
            elif command == "plugins":
                assert expect("plugin/installed", 1) == {"cwds": [str(home)]}
                assert expect("skills/list", 2)["cwds"] == [str(home)]
            elif command == "skillslist":
                assert expect("plugin/installed", 2) == {"cwds": [str(home)]}
                assert expect("skills/list", 3) == {"cwds": [str(home)], "forceReload": True}
                assert not seen("skills/config/write")
            elif command == "sections":
                assert expect("threadSection/list", 2)["cursor"] == "sections-next"
            elif command == "artifacts":
                type_text("notes")
                assert len(seen("thread/turns/list")) == 2
                assert not seen("thread/images/read")
            elif command == "export":
                page = expect("thread/turns/list", 3)
                assert page["threadId"] == "branch" and page["itemsView"] == "full"
            key("Escape")
        wait(lambda: not window(title), "dialog close")
        main.set_input_focus(X.RevertToParent, X.CurrentTime)
        return size.height

    expect("thread/list", 1)
    main = wait(window, "GTK window")
    main.set_input_focus(X.RevertToParent, X.CurrentTime)
    open_source()
    dialog("model", "Model and reasoning")
    assert not seen("turn/start") and not seen("turn/settings/update")
    empty_height = dialog("status", "Codex status")
    dialog("fork", "Branch into new chat")
    assert expect("thread/read", 1) == {"threadId": "limited", "includeTurns": False}
    assert not seen("thread/fork")  # active source
    dialog("fork", "Branch into new chat")
    fork = expect("thread/fork", 1)
    assert fork["threadId"] == "limited" and fork["sandbox"] == "read-only"
    assert fork["deferGoalContinuation"] and fork["excludeTurns"]
    assert not {"input", "dynamicTools", "path"} & fork.keys()
    assert expect("thread/name/set", 1) == {"threadId": "branch", "name": "alternate"}
    assert expect("thread/turns/list", 2)["threadId"] == "branch"
    assert not seen("turn/start") and not seen("thread/resume")
    type_text("snapshot")
    key("space")
    key("2", "Shift_L")  # @
    type_text("pri")
    assert expect("fuzzyFileSearch", 1)["roots"] == [str(home)]
    wait(suggestion_selected, "visible file choice")
    key("Tab")
    wait(lambda: not suggestion_selected(), "file picker close")
    key("4", "Shift_L")  # $
    type_text("lay")
    assert expect("skills/list", 1)["cwds"] == [str(home)]
    wait(suggestion_selected, "visible skill choice")
    key("Return")
    wait(lambda: not suggestion_selected(), "skill picker close")
    # Expanding with a mention and attachment must retain both. Enter
    # adds a line, Esc restores the normal editor without submitting it.
    key("Return", ("Control_L", "Shift_L"))
    key("Return")
    type_text("notes")
    key("Escape")
    time.sleep(0.15)
    assert not seen("turn/start")
    key("Return")
    turn = expect("turn/start", 1)
    assert (turn["threadId"], turn["input"][0]["text"]) == ("branch", "snapshot @src/print.rs \nnotes")
    assert turn["input"][1:] == [
        dict(type="skill", name="layout", path=str(home / "layout/SKILL.md")),
        dict(type="mention", name="src/print.rs", path=str(home / "src/print.rs")),
    ]
    assert dialog("status", "Codex status") > empty_height  # expanded token table
    dialog("usage", "Codex usage")
    dialog("mcp", "Codex tools")
    dialog("resources", "Codex tools")
    dialog("apps", "Codex tools")
    dialog("plugins", "Codex tools")
    dialog("skillslist", "Codex skills")
    dialog("sections", "Codex sections")
    dialog("artifacts", "Chat files")
    dialog("actions", "Actions and shortcuts")
    dialog("activity", "Activity")
    dialog("drafts", "Unsent drafts")
    dialog("prompts", "Saved prompts")
    dialog("tasks", "Tasks")
    dialog("queue", "Message queue")
    dialog("jump", "Jump to message")
    dialog("agents", "Chat agents")
    dialog("memory", "Chat memory")
    dialog("changes", "Git changes")
    dialog("export", "Export Codex chat")
    assert not seen("thread/section/move") and not seen("plugin/install")
    dialog("terminals", "Background terminals")
    assert not seen("mcpServer/tool/call") and not seen("thread/backgroundTerminals/terminate")
    assert len(seen("turn/start")) == 1

    # A match count alone can pass while a newly expanded TextView clips
    # its first lines. Check the actual highlight in the transcript, outside
    # the search field, sidebar, usage track and composer (24-bit Xvfb).
    def marked_pixels():
        size = main.get_geometry()
        frame = main.get_image(270, 130, size.width - 360, size.height - 220, X.ZPixmap, 0xffffffff)
        return frame.data.count(bytes.fromhex("76 ee 86"))

    for _ in range(3):
        key("f", "Control_L")
        wait(lambda: marked_pixels() < 400, "empty find field")
        type_text("glacierlight")
        time.sleep(0.35)
        wait(lambda: marked_pixels() >= 400, "visible match in second page of command output")
        key("Escape")

    # Real reviews report results on a root turn, with a different active
    # child as the only valid interrupt target. Steering is unsupported.
    key("slash")
    type_text("review")
    key("space")
    type_text("parser")
    key("Return")
    panel = wait(lambda: window("Codex code review"), "review picker")
    panel.set_input_focus(X.RevertToParent, X.CurrentTime)
    time.sleep(0.5)  # allow the local Git suggestions to load
    assert not seen("review/start")
    assert panel.get_geometry().height <= 565
    key("Tab")  # Cancel
    key("Tab")  # Start review
    key("Return")
    assert expect("review/start", 1) == dict(
        delivery="inline", threadId="branch", target=dict(type="custom", instructions="parser"))
    assert seen("thread/settings/update")[-1]["threadId"] == "branch"
    main.set_input_focus(X.RevertToParent, X.CurrentTime)
    type_text("draft")
    key("Return")
    assert not seen("turn/steer") and len(seen("turn/start")) == 1
    key("a", "Control_L")
    key("BackSpace")  # empty composer disables the Queue button
    key("Tab")
    key("Tab")
    key("space")
    assert expect("turn/interrupt", 1) == dict(threadId="branch", turnId="child")
    start = len(requests())  # count only requests from the concurrency exercise
    open_source()
    type_text("metered")
    key("Return")
    expect("turn/start", 1)

    key("n", "Control_L")
    type_text("first")
    key("Return")
    assert expect("turn/interrupt", 1) == {"threadId": "limited", "turnId": "metered"}
    type_text("follow")
    key("Return", "Control_L")
    # Create a reusable prompt with a field during a live turn. Merely
    # inserting it must neither steer the turn nor queue a second message.
    key("F6")
    picker = wait(lambda: window("Saved prompts"), "reusable prompt library")
    picker.set_input_focus(X.RevertToParent, X.CurrentTime)
    key("n", "Control_L")
    type_text("mytemplate")
    key("Return")
    for symbol in ("bracketleft", "bracketleft"):
        key(symbol, "Shift_L")
    type_text("word")
    for symbol in ("bracketright", "bracketright"):
        key(symbol, "Shift_L")
    key("s", "Control_L")
    type_text("mytemplate")
    key("Return")
    type_text("private")
    key("Return")
    wait(lambda: not window("Saved prompts"), "insert into draft")
    main.set_input_focus(X.RevertToParent, X.CurrentTime)
    assert not seen("turn/steer")
    key("n", "Control_L")
    type_text("second")
    key("Return")
    expect("turn/start", 4)
    assert not any(r.get("id") == "ask-alpha" for r in requests())

    # Back and Forward should visit both live pages without reloading either,
    # sending an answer or starting a turn. Return to Alpha to answer.
    key("Left", "Alt_L")
    key("Right", "Alt_L")
    assert len(seen("thread/turns/list")) == 1
    assert len(seen("turn/start")) == 4 and not seen("turn/steer")
    assert not any(r.get("id") == "ask-alpha" for r in requests())
    key("Left", "Alt_L")
    key("Tab", "Shift_L")  # Skip (Answer is disabled until text is entered)
    key("Tab", "Shift_L")
    type_text("green")
    key("Tab")
    key("Tab")
    key("space")
    answer = wait(lambda: next((r for r in requests() if r.get("id") == "ask-alpha"), None),
                  "answer for alpha")
    assert answer["result"] == {"answers": {"color": {"answers": ["green"]}}}

    key("Right", "Alt_L")
    type_text("paused")
    # Beta is current. Steer Alpha's running follow-up from the second
    # row without using either chat's unsent draft as the message.
    key("k", ("Control_L", "Shift_L"))
    tasks = wait(lambda: window("Tasks"), "task overview")
    tasks.set_input_focus(X.RevertToParent, X.CurrentTime)
    screen.sync()
    time.sleep(0.35)
    point = screen.screen().root.translate_coords(tasks, 540, 190)
    xtest.fake_input(screen, X.MotionNotify, x=point.x, y=point.y)
    for event in (X.ButtonPress, X.ButtonRelease):
        xtest.fake_input(screen, event, 1)
    screen.sync()
    time.sleep(0.35)
    assert tasks.get_geometry().height <= 565
    type_text("check")
    key("Return", "Shift_L")
    type_text("this")
    key("Return")
    background = expect("turn/steer", 1)
    assert background["threadId"] == "alpha" and background["expectedTurnId"] == "follow"
    assert background["input"] == [dict(type="text", text="check\nthis", text_elements=[])]
    key("Escape")
    wait(lambda: not window("Tasks"), "task overview close")
    main.set_input_focus(X.RevertToParent, X.CurrentTime)
    screen.sync()
    key("Return", "Control_L")
    key("Tab")  # Attach
    key("Tab")  # Model is available during regular local turns
    key("Tab")  # Stop in Beta's composer
    key("space")
    assert expect("turn/interrupt", 2) == {"threadId": "beta", "turnId": "second"}
    key("Tab", "Control_L")
    key("Return")  # Alpha's private draft must still be there
    steer = expect("turn/steer", 2)
    assert (steer["threadId"], steer["expectedTurnId"], steer["input"][0]["text"]) == (
        "alpha", "follow", "private")
    assert [(p["threadId"], p["input"][0]["text"]) for p in seen("turn/start")] == [
        ("limited", "metered"), ("alpha", "first"), ("beta", "second"), ("alpha", "follow")]
    assert len(seen("turn/interrupt")) == 2 and len(seen("turn/steer")) == 2
    key("Tab", "Control_L")
    key("Tab", "Shift_L")  # Start in Beta's paused queue
    key("space")
    resumed = expect("turn/start", 5)
    assert (resumed["threadId"], resumed["input"][0]["text"]) == ("beta", "paused")

    # Create a goal with /goal and a separate local chat limit. Only g2 is
    # still running when the backend responds to the pause and interrupts.
    key("n", "Control_L")
    open_source("gamma", 2, "goal")
    key("slash")
    type_text("goal")
    key("space")
    type_text("verify")
    key("Return")
    panel = wait(lambda: window("Codex goal"), "goal editor")
    panel.set_input_focus(X.RevertToParent, X.CurrentTime)
    key("Tab")
    type_text("200")
    key("Tab")
    key("Tab")
    key("Return")
    wait(lambda: not window("Codex goal"), "goal editor close")
    main.set_input_focus(X.RevertToParent, X.CurrentTime)
    assert expect("thread/goal/set", 1) == dict(
        origin="user", threadId="gamma", objective="verify", status="active", tokenBudget=200)
    assert expect("thread/goal/set", 2) == dict(
        origin="automatic", threadId="gamma", status="paused")
    assert expect("turn/interrupt", 3) == dict(threadId="gamma", turnId="g1")
    assert expect("turn/interrupt", 4) == dict(threadId="gamma", turnId="g2")
    assert len(seen("turn/start")) == 5  # the client never resends the objective


def run(binary, home):
    from Xlib import display

    xvfb = shutil.which(os.environ.get("XVFB", "Xvfb"))
    if not xvfb:
        raise SystemExit("Install Xvfb or set XVFB to its executable.")
    # A local MIT-MAGIC-COOKIE record with a wildcard display number. Xvfb
    # chooses its own free display atomically and reports it via -displayfd.
    auth = home / "Xauthority"
    fields = (socket.gethostname().encode(), b"", b"MIT-MAGIC-COOKIE-1", secrets.token_bytes(16))
    auth.write_bytes(struct.pack(">H", 256) + b"".join(struct.pack(">H", len(v)) + v for v in fields))
    auth.chmod(0o600)
    env = dict(HOME=str(home), CODEX_HOME=str(home), PATH=os.defpath, LANG="C.UTF-8",
               XAUTHORITY=str(auth), GTK_A11Y="none", GDK_BACKEND="x11", GSK_RENDERER="cairo",
               GSETTINGS_BACKEND="memory", DBUS_SESSION_BUS_ADDRESS=f"unix:path={home}/bus")
    for kind in ("CONFIG_HOME", "CACHE_HOME", "STATE_HOME", "DATA_HOME", "RUNTIME_DIR"):
        path = home / kind
        path.mkdir(mode=0o700)
        env["XDG_" + kind] = str(path)
    budgets = home / "STATE_HOME/codex-native/budgets"
    budgets.mkdir(parents=True)
    (budgets / "limited.json").write_text('{"limit":50,"total":0}')
    (budgets / "gamma.json").write_text('{"limit":50,"total":0}')
    config = home / "CONFIG_HOME/codex-native"
    config.mkdir()
    (config / "updates.json").write_text('{"automatic":false}')
    mock = home / "mock-codex"
    command = shlex.join([sys.executable, str(Path(__file__).resolve()), "--mock"])
    mock.write_text(f"#!/bin/sh\nexec {command}\n")
    mock.chmod(0o700)
    env["CODEX_NATIVE_BIN"] = str(mock)
    with process([Path(xvfb).resolve(), "-displayfd", "1", "-nolisten", "tcp", "-auth", str(auth),
                  "-noreset", "-screen", "0", "1280x820x24"],
                 cwd=home, env=env, stdout=subprocess.PIPE) as server:
        if not select.select([server.stdout], [], [], 10)[0]:
            raise RuntimeError("Xvfb failed to initialize")
        env["DISPLAY"] = f":{int(server.stdout.readline())}"
        os.environ["XAUTHORITY"] = str(auth)
        screen = display.Display(env["DISPLAY"])
        try:
            with process([binary], cwd=home, env=env) as app:
                exercise(app, screen, home)
        finally:
            screen.close()


if __name__ == "__main__":
    if len(sys.argv) != 2 or not __debug__:
        raise SystemExit("Usage: python3 tests/concurrent_chats.py PATH_TO_BINARY")
    if sys.argv[1] == "--mock":
        backend()
    else:
        with tempfile.TemporaryDirectory(prefix="native-gtk-") as tmp:
            run(Path(sys.argv[1]).resolve(strict=True), Path(tmp))
        print("PASS fork, status, mentions, skills, tools, apps, terminals, log search, concurrent chats, saved prompts, queue, questions, drafts, Stop and goal limits")
