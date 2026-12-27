# Codex Native

An independent Linux desktop client for [Codex](https://developers.openai.com/codex/app-server/), written in Rust with GTK 4. The window, chat history, editor, menus and previews are native widgets. The design uses [Aridlin Recovery’s Dither Press](https://github.com/aridlin/aridlin-recovery/tree/main/dither-press) artwork and screen patterns. Optional browser features run in separate processes.

[Download the latest Linux release](https://github.com/aridlin/codex-native/releases/latest) · [Install](#install) · [Commands](#commands-and-questions) · [Usage and budgets](#usage-and-chat-budgets) · [Build](#implementation-and-verification)

![Codex Native with a unified recent list and Codex or ChatGPT switch](screenshots/welcome.png)

## Install

The prebuilt x86-64 executable targets recent Linux systems with GTK 4.12 or newer and a compatible Codex app server already installed. It was built on CachyOS. Download the archive and checksum from the same [release](https://github.com/aridlin/codex-native/releases/latest). In the download directory run

```sh
sha256sum --check --ignore-missing SHA256SUMS
tar -xzf codex-native-linux-x86_64.tar.gz
cd codex-native
./install.sh
```

Open **Codex Native** from your application launcher or run `~/.local/bin/codex-native`. This is a per-user install. It leaves the official desktop client in place. To run a portable copy, open `./codex-native` directly from the unpacked folder.

**Updates** live in Settings. The installed copy checks the public GitHub release feed daily by default. It accepts a newer stable x86-64 executable only after checking its release URL, size, GitHub SHA-256 digest and ELF header. It replaces the executable atomically. Restart to use the update. Turn off **Daily updates** or use **Check and install** at any time. Portable copies never self-update. Updates require curl, network access and a writable private installation directory.

## Start a chat

The app uses your installed Codex backend, sign-in and model access. If the footer says **Run codex login**, sign in with the installed client.

You can start typing immediately. **No project** creates a private dated folder only on first send. The default is `~/Documents/Codex/YYYY-MM-DD/chat-…`. Open the tools icon beside **Remote** to choose a mounted drive or browse for a folder and save it. A selected drive gets a `Codex` directory. A specific folder is used directly. The preference is saved in `$XDG_CONFIG_HOME/codex-native/workspaces.json`, normally under `~/.config`. If a selected drive disappears, the client retains the draft and reports the problem. Changing this setting leaves earlier chats and projects in place.

Click the green project strip before sending to work in a particular folder. Use the small × to return to automatic storage. New chats start without a project. Hover over the strip to see the path.

| Action | Key or control |
| --- | --- |
| New chat | Ctrl N |
| Search conversations | Ctrl K |
| Toggle sidebar | Ctrl B |
| Attach files | Ctrl O or the paperclip |
| Paste files, a screenshot or text | Ctrl V |
| Send | Enter |
| Add a line | Shift Enter |
| Preview a local file | Ctrl P |
| Open Canvas | Ctrl Shift C |
| Save a copy from Canvas | Ctrl S |
| Interrupt the current turn | Stop |

The sidebar folds away below 980 pixels. Only your messages use bubbles. Select the command count to inspect the individual steps. Scrolling up pauses following the conversation. Use the down arrow to return to the newest line. Empty Backspace is ignored and the GTK error bell is disabled for this process. Switching chats clears drafts and closes the temporary browser.

![Chat view on an 850-pixel-wide laptop window](screenshots/laptop.png)

## Commands and questions

Use the **Plan** button or enter a command in the Codex composer.

| Command | Result |
| --- | --- |
| `/plan` or `/plan design the migration` | Select the Codex Plan preset, optionally sending the task in the same step |
| `/default` or `/default start the migration` | Switch back to Default |
| `/compact` | Ask the server to compact the active conversation context |
| `/new` or `/clear` | Start a new chat and keep the old conversation in history |
| `/help` | Show the command list |

Codex questions appear above the composer. Select a suggestion or type your own answer for each question. **Answer** submits the choices together. **Skip** returns no answers. Required questions wait for a decision. Untouched optional questions time out after 30 seconds. Interacting with an answer cancels that timer. The question form leaves the composer draft alone. Use the official sign-in screen for credentials.

![Plan mode with a selected answer](screenshots/questions.png)

## Usage and chat budgets

The left edge measures account usage. [View the settings](screenshots/settings.png). Each dot marks 10%. Hover to see the reported percentages and reset times. **Settings → Chat budgets → Account usage meter** offers Auto, weekly, both windows and short only. Auto shows the weekly window on [Pro](https://help.openai.com/en/articles/9793128-about-chatgpt-pro-tiers). When two windows appear, the hatching tracks the short window and the small triangle tracks the week. Only values reported by Codex are available.

Drag anywhere on the **right edge** to set a token limit for a single Codex chat, including a new one. The top position means unlimited. Use the arrows, Page Up, Page Down, Home or End with the handle focused. Escape cancels a drag. In **Chat budgets**, enter an exact number or adjust the scale. The default scale is one million tokens. A 30% handle on that scale means 300,000 tokens. The percentage is relative to that scale and has no conversion to plan usage.

| On reaching the cap | Behavior |
| --- | --- |
| Stop immediately (default) | Interrupt the active local turn |
| Stop gracefully | Ask Codex to leave work safe and summarize. Interrupt after 60 seconds if necessary |
| Finish current step | Ask Codex to finish only the current step. Interrupt after 20 seconds if necessary |

Budget tracking begins when enabled. Raising a cap keeps the count. Setting it to unlimited resets the count. Limits and counters persist per thread under `$XDG_STATE_HOME/codex-native/budgets`. A reached cap stops further local sends until you raise or clear it. This relies on reported token totals including input and output. A model call or handoff can overshoot. An old thread without a baseline starts with its first reported call. This local control needs the window open and cannot enforce a billing ceiling, control a separate client, stop phone-originated work or measure ChatGPT web chats.

![A per-chat budget selected on the right edge](screenshots/budget.png)

## ChatGPT and Codex history

Use the switch in [New chat](screenshots/chatgpt.png). The recent list combines Codex threads and ChatGPT titles by date, with a different icon for each source. A matching local desktop catalog, when available, supplies ChatGPT titles through a read-only query scoped to the current user and workspace. It does not supply full message text.

- **••• → Import export** loads text from a [ChatGPT export](https://help.openai.com/en/articles/7260999-exporting-your-chatgpt-history-and-data) ZIP or conversations JSON. This lasts for the session and can be cleared from the same menu.
- **Connect** opens a separate temporary browser. Sign in there yourself and choose **Sync chats**. The experimental bridge reads the visible site and submits text when you send it. Changes to the website, login restrictions or browser availability may affect it. Use the external browser shortcut if necessary.
- Codex threads use the app server. The ChatGPT bridge does not receive Codex attachments or tool access. It cannot provide all desktop integrations.

## Files, media and Canvas

Codex can display generated images, local image links, audio and video in the conversation. Play media with the inline controls. Remote media links do not trigger background downloads. A file link or **Ctrl P** opens a side preview. PDFs support page navigation. ODT, DOCX and supported office documents show extracted text, so layout can differ. The preview can take the full width on small screens.

Fenced code blocks offer copy and **Canvas** actions. Open a code block or start an empty local Canvas with **Ctrl Shift C**. Edit text with syntax highlighting, undo, redo and Save As. This editor does not run code or synchronize to hosted ChatGPT Canvas.

| PDF preview | Editable Canvas |
| --- | --- |
| ![Two page document preview](screenshots/preview.png) | ![Rust in Canvas](screenshots/canvas.png) |

![Generated artwork displayed inside a message](screenshots/image.png)

## Approvals without a blocked chat

**Auto review** is selected by default. Codex reviews supported tool requests using `approvalsReviewer=auto_review` and `approvalPolicy=on-request`. Choose **Ask me** for manual decisions. The independent sandbox control starts in **Read only**. Choose **Workspace write** before sending if Codex needs to edit your project. The app checks the sandbox and reviewer returned by the server before starting work.

When a command, network access, change, permission or browser action needs your decision, an inline review shows what was requested. You can type while it counts down.

- **Allow once** accepts that action. A permission request marked **Allow for turn** is scoped to the current turn. **Decline** closes the request.
- **Later**, or 30 seconds with no answer, returns a negative decision, keeps the request in the chat and asks Codex to continue independent work. If the task depends entirely on that action, Codex may finish the turn.
- **Review → Approve retry** sends a steering message to the active turn. If that turn has ended, it starts a follow-up in the same chat and preserves your draft and attachments. A matching request can use the decision once. Different commands, scopes, targets or patches require their own review. Managed human checkpoints and terminal input can require a fresh decision.
- Deferred requests stay in the open chat for this session. **Dismiss** drops one, and **Stop**, switching chats or closing the app clears the queue. Approval does not guarantee that the model will retry or that the backend will allow the action.

## Attachments

Drop local files onto the composer, use the picker or paste. Click a chip to remove it. Attachments are sent with your message. You can select up to 16 files with 40 MiB of inline data in total.

| Chip | What Codex receives |
| --- | --- |
| IMG | An image input for PNG, JPEG, GIF, WebP or a pasted picture, up to 20 MiB each |
| TEXT | UTF-8 data up to 64 KiB, included in the message |
| PATH | The local path of another file. Reading it depends on backend permissions |

Sending a local file reference to Codex is separate from uploading its contents to a website.

## Browser

Turn on the **globe** next to the paperclip before the first send. This registers the `native_browser` tool. A separate, visible browser starts on first use with a temporary profile. The globe can be enabled again for a known browser chat or one with a browser call in the loaded history. Sign-ins from your usual browser are separate. Turning the globe off closes the temporary browser.

The tool returns excerpts of visible page text and numbered controls to Codex. It supports opening public HTTPS pages, reading, scrolling, going back, clicking, filling fields, uploading attached files, downloading supported files and closing the window. It does not expose a general script executor. Some sites need pop-ups, hidden upload controls, WebSockets or other features this limited browser does not support.

**Auto review** uses local rules for browser actions. Routine navigation, searches, clicks and supported downloads can proceed unattended. For an unattended upload, attach the file to the current message and explicitly request an upload to the exact destination hostname. If attaching several files, include the desired filename. Cross-site transfers, ambiguous destinations and consequential actions can bring up the review strip. **Ask me** reviews navigation, clicks, fills and transfers individually.

Uploads and downloads support common audio, video, image, PDF and text formats up to 40 MiB per file. Downloads go to the desktop Downloads folder under `Codex Native`. Existing names are preserved by adding a number. The client never launches downloaded files. The size check limits what is saved, though the browser may buffer data first.

Only enable the tool for sites you trust. The browser checks labels and form types for sensitive actions. A website can still behave unexpectedly or transmit data immediately when a file is selected. Handle sign-in, personal details, checkout and payment yourself. For example, Codex can help compare listings on Allegro and leave the site open for you. This release has not been tested with a live shopping account.

## Phone access

**Remote → Enable → Pair phone** uses the installed server's experimental remote control and pairing calls. Scan the QR code privately with your own phone while signed into the same ChatGPT account and workspace. Complete any verification on the phone. Keep this client open and the computer awake. Closing the panel leaves access enabled. Use **Disable** to stop it. A paired device may have access to local chats, files and tools. Keep pairing codes private.

The native client requests session-only host access, starts with access off and does not create its own network listener. Linux hosting is experimental. OpenAI's [Remote connections guide](https://learn.chatgpt.com/docs/remote-connections) lists macOS and Windows hosts. Availability depends on your backend, account and workspace. The QR flow was checked with synthetic pairing data. Actual ChatGPT mobile pairing on Linux is unverified.

## Implementation and verification

The client prefers the installed desktop backend at `/usr/lib/chatgpt/resources/codex`, then `codex` on PATH. Set `CODEX_NATIVE_BIN` to an absolute executable path to override it. The desktop reference was package 26.1218.51550 with Codex 0.180.0-alpha.5.1. The native client identifies itself as `codex_native`. It uses the [Codex app server](https://developers.openai.com/codex/app-server/) via standard input and output, including thread listing, loading, resuming, streaming, steering and interruption. The server loads normal project instructions and configuration. The client supplies no replacement base or developer prompt.

A regular launch requests thread metadata from your Codex profile. Live messages can consume usage, change conversation history and invoke your configured tools. Only one active conversation is supported. Avoid editing the same thread from multiple clients simultaneously. Desktop-specific injected instructions, hosted integrations, third-party MCP elicitation forms, terminals, voice and full diff review are outside this build.

The executable needs GTK 4.12 or later and compatible Linux system libraries. Archivo Black and IBM Plex Mono provide the intended typography. Phone QR rendering uses `/usr/bin/qrencode`. The optional browser uses Node, the installed ChatGPT package's Playwright Core at `/usr/lib/chatgpt/resources/cua_node/lib/node_modules/playwright-core`, and an installed Playwright Chromium or Firefox, or a supported system Chromium. The helper scripts are embedded in the binary.

Optional Linux tools include `sqlite3` for desktop titles, `unzip` for ZIP and office text, Poppler’s `pdfinfo` and `pdftocairo` for PDFs, ImageMagick, `prlimit` and `timeout` for previews, and a working GTK media backend with suitable GStreamer codecs for playback. Compile from source if your distribution has older runtime libraries. Use Rust 1.90 or later with Cargo, pkg-config, a C toolchain and GTK 4 development headers.

Recovery's mast, fold, track and rule artwork is compiled from `art/`. Dither Press contours, registration marks and six screen patterns at nine densities are drawn in Rust. Live text updates are batched by frame. The progress meter only listens to the frame clock while busy.

```sh
cargo build --locked --release
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
./install.sh target/release/codex-native
```

### Verification

The screenshots were captured from GTK on private offscreen Xvfb displays with synthetic chats, example documents and sample usage data. Tests cover the Dither Press masks, message parsing, attachments, chat budgets, automatic update validation and other client behavior. The GUI checks include a right-edge drag, all three stop modes, choice submission, text entry and file previews. The bundled Codex app server was also exercised with a temporary profile and a local model fixture for Plan and Default questions, token updates, attachments, project instructions, browser calls and delayed approvals.

Testing did not involve a personal ChatGPT session, phone pairing, a real purchase or a performance benchmark. This is an independent project. OpenAI does not publish or support this client.
