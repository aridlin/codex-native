# Native chat GTK regression

The GTK app in this test talks to a synthetic OAuth provider on a private loopback network. No external service, logged-in browser, API key or desktop profile is needed. A fake system URL handler completes the local redirect. The test only works with a **debug** executable compiled with the fixture registration below.

Use Linux with unprivileged user namespaces, Bubblewrap, the app's normal build dependencies, Xvfb with XTEST, system Python 3 with python-xlib, GIO and update-desktop-database. Run as a regular user from the repository root.

```sh
CODEX_NATIVE_CHAT_REGISTRATION='{"service":"http://127.0.0.1:39155","authorize":"http://127.0.0.1:39155/authorize","token":"http://127.0.0.1:39155/token","client_id":"local-demo","scopes":["conversations"]}' \
  cargo build --locked --target-dir target/native-chat-test
bash tests/native_chat/run.sh target/native-chat-test/debug/codex-native
```

Append `full`, `spring` or `alpha` to select one scenario. By default all run in fresh profiles on authenticated Xvfb displays.

- **full** checks Cancel, consent, PKCE, history, the current branch, new and existing sends, both refreshes, offline reading, unsent drafts and clearing local copies.
- **spring** and **alpha** switch tabs during a reply in a new and an existing conversation respectively. Stop must restore the draft and ignore a late reply without resending.

The server holds the final chunk until the test copies the partial response directly from GTK. The fixture checks the request count and the parent message ID. If Xvfb is outside PATH, set `XVFB` to its absolute path. The XTEST clicks assume the default 850 × 565 layout. To match the app's typography, set `TEST_FONTS` to a directory containing only IBM Plex Mono and Archivo Black font files.

## Direct ChatGPT plan transport

This suite uses Python's `cryptography` package and generates a temporary RSA signing key in the private test process. Both the synthetic issuer and inference API run on loopback. The debug port is a compile-time option and the release build ignores it. Use a separate target directory with no history registration.

```sh
unset CODEX_NATIVE_CHAT_REGISTRATION
CODEX_NATIVE_PLAN_TEST_PORT=39155 cargo build --locked --target-dir target/plan-test
bash tests/native_chat/run.sh target/plan-test/debug/codex-native \
    drop-plan files-plan model-plan profile-plan save-plan plan stop-plan nonce audience expired issuer signature permission
```

- **drop-plan** disconnects after streaming an unfinished multilingual reply character by character. The test checks the restored draft, copies the full partial reply and discards it. It then manually resends once and checks that only the successful turn reached history.
- **profile-plan** edits memory and instructions, checks the separate user context and instructions field in the request, checks the private profile file, restarts the app, verifies recovery through GTK and then disables memory, clears instructions and removes the saved profile. Neither field may appear in the next request or as a separate entry in local history.
- **model-plan** selects a model and an advertised effort in the GTK picker, then verifies the registration default and outgoing request. After a restart it changes the new-chat default and verifies that a saved conversation still sends its original pair. The other scenarios require the reasoning override to be absent.
- **files-plan** requires PyGObject and GTK 4. It pastes three synthetic files, checks the exact request parts, removes the originals and reopens the chat. The next request must contain just the chat text. Completed local history contains the display names.
- **save-plan** opts into local history, checks the file after the first completed response, restarts the real app and signs back in. It opens the saved chat, verifies the restored answer through the GTK clipboard, continues the conversation and deletes it with a draft in the composer.
- **plan** checks registration, PKCE, signed identity, model discovery, refresh, incremental text in GTK, two-turn context, final text and revocation.
- **stop-plan** interrupts a partial answer, checks the restored draft and partial clipboard after a late server completion, signs out and signs in with the issued client ID. The registration file must be private and contain no fixture credentials.
- The remaining cases in this command return an invalid identity or missing plan permission. Each must stop before requesting models or inference.

The test uses synthetic prompts and verifies that the ChatGPT tab does not start a Codex task. A passing run does not establish eligibility or authorization on a live OpenAI account.

For optional real-time deadline checks, run the launcher separately with `active-plan` and `idle-plan`. Each takes just over two minutes. The first must finish and save all text after five 25-second intervals. The second keeps the connection open with no new data and checks the partial text and restored prompt before the server closes.

### Opt-in saved login

Install GNOME Keyring, D-Bus, libsecret's `secret-tool` and GNU coreutils for the following checks. Use the same debug build and the isolated launcher above.

```sh
bash tests/native_chat/run.sh target/plan-test/debug/codex-native keyring key-expiry key-forget
```

Each scenario creates a private session bus and a disposable keyring inside Bubblewrap. The first launch approves a synthetic login with history disabled. The second launch checks that the browser flow ran only once. The tests cover the cross-process lock, a temporary outage followed by successful renewal, rotation, expiration and removal from the account picker. Sign-out must remove the synthetic item and the registry reference.
