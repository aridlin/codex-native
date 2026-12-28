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
