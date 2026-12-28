# Native conversation transport

The [GTK client](../src/chat/native.rs) uses two separate transports. Neither embeds a browser. The system browser opens for interactive sign-in.

## ChatGPT plan

[PlanLogin and Plan](src/plan.rs) implement [OpenAI's open-source client flow](https://developers.openai.com/siwc/token-sharing-open-source/sign-in). The host saves an installation identifier and registration bindings. The library uses PKCE, validates the callback state and issued client ID, checks the signed identity against the issuer's JWKS and requires explicit direct plan permission. Access tokens stay in memory. The optional [renewal path](src/plan/renewal.rs) persists the renewable grant and its binding only through the host's [Linux keyring adapter](../src/chat/native/direct/vault.rs). Each saved registration has one active directory lock across processes, and refreshes are serialized within that process. The host checks the verified identity binding before renewal. Explicit sign-out attempts revocation before local removal.

The [model catalog](src/plan/catalog.rs) keeps the visible models and reasoning levels advertised at sign-in. A turn snapshots the selected pair. The transport validates both against the current catalog and sends `reasoning.effort` only for an explicit, supported choice. A registration can keep its own default independently of saved local chats.

Only the signed-in model catalog and streaming Responses endpoint accept this grant. Completed turns are assembled locally and supplied as text on the next send. [Current attachments](src/plan/files.rs) become inline image, document or text parts in that request. The transport takes bytes and display names. It never opens a local path, fetches a URL or creates a separate remote file. The client never asks for a personal conversation with a plan grant. A disconnected stream is incomplete unless a completion event arrived. Responses use a 120-second limit on each blocking read and a 15-minute limit on the whole request. Each text delta goes into a [per-turn buffer](../src/chat/native/streaming.rs). The worker signals GTK only when the buffer transitions from empty to nonempty. Stop and transport failures leave the interrupted text available to copy in the current tab. A debug-only loopback provider exercises these paths without user credentials. Live sign-in reached the model catalog. Live inference remains unverified.

[Direct request options](src/plan/options.rs) keep editable client instructions separate from user-level memory. The host scopes profiles by verified identity and registration, checks them again before each turn and excludes them from saved turn records. No profile is sourced from the project, Codex or a browser.

## Separate history protocol

This protocol requires a separate trusted build-time registration. The release has none. A synthetic provider exercises the history and streaming methods. Personal ChatGPT conversations use the optional website bridge. Codex uses its own app server.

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
