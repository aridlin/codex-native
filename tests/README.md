# Native chat integration tests

Run this from the repository root with Python 3.9+, `python-xlib` and Xvfb with XTEST support. Pass the native executable as the only argument. A portable build works too.

```sh
cargo build --locked
python3 tests/concurrent_chats.py target/debug/codex-native
python3 tests/reconnect.py target/debug/codex-native
python3 -B tests/remote.py target/debug/codex-native
python3 -B tests/select_chats.py target/debug/codex-native
python3 -B tests/approvals.py target/debug/codex-native
python3 -B tests/last_chat.py target/debug/codex-native
python3 -B tests/bookmarks.py target/debug/codex-native
python3 -B tests/chat_access.py target/debug/codex-native
python3 -B tests/tabs.py target/debug/codex-native
python3 -B tests/review_comments.py target/debug/codex-native
```

Set `XVFB` to an executable path if Xvfb is outside `PATH`. If the system temporary directory forbids execution, set `TMPDIR` to a writable directory that permits it.

Each test starts a private, authenticated X11 display with TCP disabled. It creates a temporary profile, disables update checks and substitutes a synthetic stdio backend. It needs no Codex account, real desktop session or network access. The temporary files and child processes are cleaned up on exit.

## Optional ChatGPT browser check

Run `python3 -B tests/chat_web.py` from the repository root with the desktop Playwright package, Node and Chromium installed. Set `PLAYWRIGHT_BROWSERS_PATH` to an installed Playwright browser directory if necessary. The test substitutes a loopback website before launching the browser helper and uses a private X11 display with a fresh temporary profile. It checks delayed sidebar opening, the number of visible windows, draft protection, sign-in fallback and cleanup. It can run with only loopback networking.

## Review comments

`review_comments.py` opens a saved chat on a laptop-sized display and uses `/diff`. The selection ends at the beginning of a context line. The test verifies the exact two added lines, filename, line numbers and note in the autosaved draft, then checks that a single Undo clears it. No task should resume or start.

## Chat access

`chat_access.py` changes the sandbox between turns in a single conversation. It checks that an unexpected network permission in the server response restores read-only access, preserves the draft and prevents an automatic send.

## Reconnect

`reconnect.py` starts with a missing executable, restores it, then interrupts a history load and a running task. A failed, malformed or incomplete account response must keep the app offline. Reconnecting with the same account preserves the draft but clears old approval requests. Switching accounts must never forward the earlier thread ID or unsent draft. The test checks that only an explicit Send resumes the thread.

The test also checks orange unread markers through the outgoing read receipts. Dropping the connection during a load, changing a revision mid-reload or returning no saved messages must leave unseen work unread. A successful reload of the current revision sends exactly one receipt.

## Last chat

`last_chat.py` prepares a saved reading position outside the first page of history. Startup must wait for Alt ← before requesting the thread. Returning to the earlier page keeps the new result unread. A second run with a different workspace verifies that the saved thread ID stays local. Neither run should resume the chat or send a prompt.

## Bookmarks

`bookmarks.py` opens F9 with five saved labels. It filters to two rows and uses the keyboard to choose the second. The target is on an older page outside Recent. A new result must stay unread. In a separate workspace the same keys must trigger no lookup. Neither run may start or resume a chat.

## Remote

`remote.py` starts with phone access off and drops the first enable reply. After 12 seconds the panel must offer Retry. The test checks the saved preference before and after the retry, sends the delayed reply after the newer connection succeeds, pairs a synthetic device, then turns access off. This exercises the client with an isolated backend. Live mobile pairing requires a compatible account and phone.

## Select chats

`select_chats.py` opens the batch archive dialog. It cancels during review and then tests Stop while the backend is checking a selected conversation. In the final pass the backend returns renamed, updated, busy and mismatched threads. Only the unchanged, idle conversation can be archived.

## Approvals

`approvals.py` runs for about 35 seconds. It answers the second request first, waits for the real 30-second timeout and checks the negative reply and steering target. It then requests one retry. A different command must still require review. A matching command can use the grant only once. The server records decisions without running commands.

## Chat tabs

`tabs.py` opens three drafts with Ctrl+T, tiles the window from 1120 × 700 to 620 × 460 in one step and checks the actual window size, minimum size hints and selected draft. It cycles through the drafts with Ctrl+Tab and Ctrl+Shift+Tab. It uses Ctrl+Shift+W to pop out the third draft, edits it in the new window and docks it with the same shortcut. The test reads the selected text through the private X11 clipboard and verifies that all three drafts survive on a single backend connection without starting or resuming any chats. It checks Ctrl+1, Ctrl+2, an out-of-range tab number and Ctrl+9. Closing immediately after a detached edit must save three drafts with private permissions and ignore a fourth with only spaces.

## Native chat transport

The [native GTK suite](native_chat/README.md) uses an isolated loopback provider. It checks login, text streaming, history and Stop in both new and existing chats. It requires a separate debug build.

## Concurrent chats

With two local tasks and separate drafts, the test sends a multiline message from Tasks to a background turn. It checks the exact thread ID, expected turn ID and text before sending the two original drafts independently.

The test expands the composer with a file mention and a skill attached, adds a line with Enter and closes it with Esc. It checks that nothing was sent, then verifies the exact multiline text and both structured inputs on Send.

The test opens and cancels `/model` without starting a turn or changing a running task. It opens `/status` with and without a token snapshot and checks both dialogs fit 850 × 565. It tries `/fork` on a busy chat, retries when idle and verifies a read-only branch with no automatic turn. Only the child gets renamed. In the new chat, it selects a file with `@` and a skill with `$`. It checks the search folder and verifies that the structured inputs accompany the first explicit send.

The branch also receives twelve synthetic command results. The test opens `/mcp`, `/apps` and `/terminals`, checks discovery and pagination, then verifies that browsing alone never invokes a tool, stops a command or sends a turn. It opens Find three times and checks for the green highlight in the rendered transcript on the second page of results. This catches a GTK layout issue where the match counter updated while the line itself remained clipped.

The branch opens `/plugins`, `/skillslist`, `/sections`, `/artifacts` and `/export`. Browsing skills must refresh the current folder and leave the profile unchanged. The test checks plugin discovery in the chat folder, the next page of sections and a full history request for the correct export. Filtering chat files uses the loaded messages without fetching history again. These dialogs must never start a new turn, install a plugin or move a chat by themselves.

It also opens `/usage` with a local profile and `/resources` with paginated server listings, verifying that neither account history nor resource contents are fetched in those conditions. It opens `/actions`, `/activity`, `/drafts`, `/tasks`, `/jump` and `/queue` in the same 850 × 565 window and dismisses each with Escape. It also opens `/agents`, `/memory` and `/changes` on the same branch. It checks the current account and parent filters on the agent list, that showing memory status neither reads the selected summary nor changes eligibility, and that the Git dialog can be closed outside a repository.

The branch then runs a custom code review. The test checks that the dialog waits for confirmation, the custom target is sent inline, the client avoids unsupported steering and Stop interrupts the matching child even after an unrelated turn starts.

The concurrency exercise uses three conversations. It visits running tasks using Back, Forward and Ctrl Tab. Neither history direction may reload a live page or answer a question. One hits a background token limit. A second runs a queued follow-up and receives a question. During this task the test uses F6 to save, search, fill and insert a prompt. It verifies the draft survives switching chats and only reaches the server when deliberately sent. The third chat is stopped and its queue stays paused until manually restarted. The test checks the outgoing thread IDs, turn IDs, answer and message text.

Finally the test starts a goal with `/goal` in a saved chat with a separate token limit. The backend crosses that limit and starts a second automatic turn before it processes the pause. The client must pause the goal, interrupt both turns by ID and avoid sending the objective as a duplicate message.

A successful run ends with `PASS`. If a keyboard navigation test times out after a UI change, check the tab order around the history list, question, composer and queue controls.
