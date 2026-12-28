# Native conversation transport

The [GTK client](../src/chat/native.rs) uses this Rust library to sign in, load and refresh history, and stream replies. The native connection has no WebView, browser worker or JavaScript runtime. A distributor must supply a trusted client registration when building. The release has no production registration.

**Current status** — The local tests cover the protocol end to end with a synthetic provider. Personal ChatGPT sign-in and live access are unverified. The library has no registered ChatGPT client identity or production configuration. The desktop app's existing ChatGPT connection still uses the optional browser bridge. Codex uses its own app server.

## What runs

- [Sign-in](src/login.rs) uses OAuth 2 authorization code with PKCE for a registered public client. The host opens the authorization URL once. The library checks the local callback, exchanges the code, keeps the issued credentials in memory, and refreshes before an expired grant is needed. It has no credential import path.
- [HTTP](src/lib.rs) uses ureq with Rustls. Service URLs require HTTPS except for loopback fixtures. Requests have timeouts and size limits. Redirects are disabled. The library does not automatically resubmit failed turns.
- [History](src/transcript.rs) uses offset pagination and follows the selected leaf back through its parents. It filters hidden content and tool messages and rejects inconsistent conversation IDs, cycles and missing parents.
- [Replies](src/stream.rs) use [server-sent events](src/sse.rs). The text path accepts full snapshots and a subset of incremental updates. It reports incomplete streams separately and returns the conversation ID for a follow-up.

This is a clean implementation of the text path. WebSocket delivery, service-specific preparation, file uploads, multimodal output, and durable credentials are outside this module. GTK owns the connection, clears account-specific copies on disconnect, and routes streaming updates to the originating tab. Stopping local receipt restores the draft without replaying the send. The login test checks a standard OAuth flow. It cannot establish that a provider will grant an independent application access to its users' personal conversations.

## Verify locally

The [GTK regression suite](../tests/native_chat/README.md) exercises the whole app with a disposable issuer, including tab switches while a reply is in flight. To run the transport tests alone, use the commands below.

```sh
cargo test --locked --manifest-path native-chat/Cargo.toml
cargo clippy --locked --manifest-path native-chat/Cargo.toml --all-targets -- -D warnings
```

The [login tests](tests/login.rs) use disposable loopback listeners and a fake issuer. They check the PKCE verifier, reject a mismatched callback, renew an expired grant, submit a message, read the stream and reopen the same thread. The [HTTP tests](tests/loopback.rs) check outbound requests, pagination, branching, split Unicode characters, dropped connections and redirect handling. No production service or stored account is used.
