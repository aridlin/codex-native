# Native conversation transport

This independent Rust library implements the first part of the chat networking port. It has no WebView, browser worker, or JavaScript runtime. It is included as source, separate from the GTK executable.

**Current status** — The local tests cover the protocol end to end with a synthetic provider. Personal ChatGPT sign-in and live access are unverified. The library has no registered ChatGPT client identity or production configuration. The desktop app's existing ChatGPT connection still uses the optional browser bridge. Codex uses its own app server.

## What runs

- [Sign-in](src/login.rs) uses OAuth 2 authorization code with PKCE for a registered public client. The host opens the authorization URL once. The library checks the local callback, exchanges the code, keeps the issued credentials in memory, and refreshes before an expired grant is needed. It has no credential import path.
- [HTTP](src/lib.rs) uses ureq with Rustls. Service URLs require HTTPS except for loopback fixtures. Requests have timeouts and size limits. Redirects are disabled. The library does not automatically resubmit failed turns.
- [History](src/transcript.rs) uses offset pagination and follows the selected leaf back through its parents. It filters hidden content and tool messages and rejects inconsistent conversation IDs, cycles and missing parents.
- [Replies](src/stream.rs) use [server-sent events](src/sse.rs). The text path accepts full snapshots and a subset of incremental updates. It reports incomplete streams separately and returns the conversation ID for a follow-up.

This is a clean implementation of the text path. WebSocket delivery, service-specific preparation, file uploads, multimodal output, durable credentials and the GTK account switch are outside this module. The login test checks a standard OAuth flow. It cannot establish that a provider will grant an independent application access to its users' personal conversations.

## Verify locally

```sh
cargo test --locked --manifest-path native-chat/Cargo.toml
cargo clippy --locked --manifest-path native-chat/Cargo.toml --all-targets -- -D warnings
```

The [login tests](tests/login.rs) use disposable loopback listeners and a fake issuer. They check the PKCE verifier, reject a mismatched callback, renew an expired grant, submit a message, read the stream and reopen the same thread. The [HTTP tests](tests/loopback.rs) check outbound requests, pagination, branching, split Unicode characters, dropped connections and redirect handling. No production service or stored account is used.
