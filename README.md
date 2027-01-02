# Codex Native

An independent Linux desktop client for [Codex](https://developers.openai.com/codex/app-server/), written in Rust with GTK 4. The window, chat history, editor, menus and previews are native widgets. The design uses [Aridlin Recovery’s Dither Press](https://github.com/aridlin/aridlin-recovery/tree/main/dither-press) artwork and screen patterns. Optional browser features run in separate processes.

[Android companion](#android-companion) · [Download the latest Linux release](https://github.com/aridlin/codex-native/releases/latest) · [Install](#install) · [Commands](#commands-and-questions) · [Usage and budgets](#usage-and-chat-budgets) · [Build](#implementation-and-verification)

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

**Settings → App** includes automatic updates and desktop alerts. The installed copy checks the latest public GitHub release daily by default. Turn off **Daily updates** or use **Check and install** at any time. Portable copies never self-update. Updates require curl, network access and a writable private installation directory.

Starting with v0.21.0, update checks use the direct release link for `SHA256SUMS`. This avoids the anonymous GitHub API quota. The [release helper](tools/release_checksums.py) checks the uploaded files against GitHub’s sizes and digests before publication. The app checks the repository and version in the redirect, then verifies the release tag, executable size, SHA-256 and x86-64 ELF header. Only a newer stable binary can replace the installed one. Replacement is atomic. Reopen Codex Native to use it.

If GitHub’s public release feed is rate limited, the updater respects the reported reset time. Other failures schedule a retry after an hour. This retry time survives restarts. A successful check returns to the daily schedule. With automatic updates off, no retries run. The client never uses your GitHub CLI credentials for updates.

## Start a chat

The app shares your installed Codex backend, sign-in and model access. When the server requests authentication, select [**Sign in → Open browser**](screenshots/sign-in.png) and finish in your default browser. Save drafts before changing accounts. Other clients using this Codex profile share the change. You can also run `codex login` in a terminal. The optional ChatGPT web browser has a separate sign-in.

You can start typing immediately. **No project** creates a private dated folder when you first send a message or save or start a goal. Starting a workspace terminal also creates this folder. The default is `~/Documents/Codex/YYYY-MM-DD/chat-…`. Open the tools icon beside **Remote** to choose a mounted drive or browse for a folder and save it. A selected drive gets a `Codex` directory. A specific folder is used directly. The preference is saved in `$XDG_CONFIG_HOME/codex-native/workspaces.json`, normally under `~/.config`. If a selected drive disappears, the client retains the draft and reports the problem. Changing this setting leaves earlier chats and projects in place.

Click the green project strip before sending to work in a particular folder. Use the small × to return to automatic storage. New chats start without a project. Hover over the strip to see the path.

| Action | Key or control |
| --- | --- |
| Find an action or keyboard shortcut | F1, Ctrl . or `/actions` |
| Revisit alerts | Ctrl Shift X or `/activity` |
| New chat | Ctrl N |
| Return to the previous chat or go forward | Alt ← or Alt →, or the title bar arrows |
| Open a tab | Ctrl T, + in the header, or middle-click a chat in Recent |
| Cycle through tabs or background Codex tasks | Ctrl Tab or Ctrl Shift Tab |
| Jump to one of the first eight tabs or the last tab | Ctrl 1–8 or Ctrl 9 |
| Move the current tab to a new window or dock it | Ctrl Shift W |
| Close a tab, or dock a detached window | Ctrl W |
| Search open, detached and recently closed tabs | F10 or `/tabs` |
| Reopen the last closed tab | Alt Shift T |
| See which chats need attention | Ctrl Shift K or `/tasks` |
| Filter conversations | Recent ▾ above the chat list |
| Mark, archive or restore several chats | F8 or `/manage` |
| See progress for the current or most recent live turn | F4, the footer timer or `/progress` |
| Manage queued follow-ups in this window | Ctrl Shift Q or `/queue` |
| Inspect pending messages held by Codex | `/serverqueue` |
| Open a bookmarked Codex reply | F9 or `/bookmarks` |
| Jump to one of your messages | Ctrl Shift N or `/jump` |
| Quote selected message text or code in a draft | Ctrl R with text selected in the chat |
| Choose a model and reasoning level | Ctrl Shift I or `/model` |
| Find an unsent draft | Ctrl Shift D or `/drafts` |
| Save, edit or reuse a prompt | F6 or `/prompts` |
| Filter or organize Codex chats | Ctrl Shift O or `/sections` |
| Export a Codex or ChatGPT chat | Recent → ••• → Export chat to Markdown or PDF, or `/export` in Codex |
| Dictate or transcribe a recording locally | F2 or `/dictate` |
| Focus a question | Ctrl Shift A |
| Review pending and deferred requests or see Auto review decisions | F7 or `/approvals` |
| Reconnect when offline | Ctrl Shift L |
| Filter Codex and ChatGPT titles | Ctrl K |
| Search Codex or local ChatGPT messages across chats | Ctrl Shift F |
| Find in this chat | Ctrl F, Enter or F3 for next, Shift Enter or Shift F3 for previous, Esc to close |
| Toggle sidebar | Ctrl B |
| Change chat text size | Ctrl + or Ctrl −, Ctrl scroll, Ctrl 0 to reset |
| Attach files | Ctrl O or the paperclip |
| Review and reorder attachments | Alt O, then Alt ↑ or Alt ↓ |
| Browse the chat folder | Ctrl Shift E or `/files` |
| Find and save files from messages | Ctrl Shift J or `/artifacts` |
| Find a tool or mention an app | Ctrl Shift M |
| Manage skills | Ctrl Shift S or `/skillslist` |
| Open or hide the workspace terminal | Ctrl + backtick or `/terminal` |
| Inspect background commands | Ctrl Shift T |
| See allowance, token activity and chat estimates | Ctrl Shift P or `/usage` |
| Browse MCP resources | Ctrl Shift M → Resources or `/resources` |
| Inspect delegated tasks | Ctrl Shift B or `/agents` |
| Review the Git working tree | Ctrl Shift H or `/changes` |
| Comment on a line or selection in a Codex or Git diff | Ctrl Shift M with the diff focused |
| Open or create a Git worktree | `/worktrees` or Ctrl T inside Git changes |
| Review this chat’s memory options | Ctrl Shift Y or `/memory` |
| Mention a file or select a skill | Type `@` or `$` in the composer |
| Paste files, a screenshot or text | Ctrl V |
| Send or steer the current task | Enter in the compact message field |
| Expand or restore a draft | Ctrl Shift Enter, or Esc to return from the editor |
| Queue a follow-up during a task | Ctrl Enter |
| Manage a persistent Codex goal | Ctrl Shift G or the flag |
| Ask Codex to review code | Ctrl Shift R or `/review` |
| Recall an earlier prompt or return to the draft | Alt ↑ and Alt ↓, Esc to restore the draft |
| Add a line | Shift Enter, or Enter in the expanded editor |
| Preview a local file | Ctrl P |
| Open or return to Canvas | Ctrl Shift C |
| Toggle Markdown preview or switch a table to source | Ctrl M in Canvas, Markdown, CSV or TSV |
| Switch Canvas documents | Ctrl Page Up or Ctrl Page Down with Preview focused |
| Close one Canvas document | Ctrl W with Canvas focused |
| Compare edits with the opened or last saved Canvas | Ctrl D in Canvas |
| Find and replace in Canvas | Ctrl H |
| Save a copy from Canvas | Ctrl S |
| Interrupt the current turn | Stop |

Opening a preview keeps your sidebar setting. Use **Open in Files** to select the previewed file in Aridlin Files. Version 0.3.8 or later reuses a matching folder tab or adds one in the running window. The sidebar folds away below 980 pixels. In an open chat up to 820 pixels tall or under 740 pixels wide, the folder menu in the title bar holds project, sandbox, review, model and reasoning controls. The message field shares a row with its actions. The app remembers your model, the reasoning level for each model, and review choice. New chats keep browser access off and start in Read only. Only your messages use bubbles. Select the command count to inspect the individual steps. **Ctrl F** searches loaded messages, code and collapsed commands. Load older turns to include them. Empty Backspace is ignored and the GTK error bell is disabled for this process.

Below 820 pixels wide, open the file tree menu next to the flag for Canvas, file previews, the chat folder and files from messages. **Browse folder** appears when the chat has a working folder. Below 740 pixels, the phone icon opens Remote. Its status mark stays visible.

![The compact file menu in a 620 × 460 tiled window](screenshots/tiled-files.png)

During a local task, **Model & Reasoning** in the compact menu opens the turn picker when available. Change **Read only** or **Workspace write** and review settings between tasks in the same conversation. Pause an active goal first. Choose a specific model to see supported reasoning levels.

The view follows streaming replies and late-loading media until you scroll up. Long multiline replies render in smaller selectable pieces while streaming. Full formatting returns on completion. While you read, it keeps the visible message in place as older pages or images load. [**NEW ↓**](screenshots/new-reply.png) means more reply or plan text arrived. Click it or scroll to the bottom to resume following.

![Chat view on an 850-pixel-wide laptop window](screenshots/laptop.png)

![Steer, Queue and Stop during a task at 620 × 460](screenshots/tiled-task.png)

The [message field](screenshots/wrapped-draft.png) grows as you type or paste, including when a line wraps. For longer prompts, click the diagonal arrows in the message field or press **Ctrl Shift Enter**. The editor takes over the conversation area. The counter shows lines and characters. **Enter** adds a line. Click **Send** when ready, or use **Done** or **Esc** to return with the same draft, attachments and undo history. While Codex is working, you can still steer, queue, answer questions and review requests. If the task finishes while the transcript is covered, the chat stays orange until you see the result.

![Expanded draft with a pending question on an 850 by 565 display](screenshots/expanded-draft.png)

### Dictate locally

Press **F2** in either composer, right-click the message field and choose **Dictate locally**, or type **/dictate** in Codex. Choose **Record** to start the microphone, then **Stop**, or open a local **Audio file**. Each clip can run for up to two minutes. Files can be up to 128 MiB.

Review the transcript, add another clip or edit the words. **Insert** puts the text in your draft. You decide when to send it. **Cancel** discards the session. The client uses a private temporary directory and removes it when processing ends.

![Reviewing a local transcript before adding it to a draft](screenshots/dictation.png)

You need FFmpeg with the `fd` input protocol, a local Whisper executable and a compatible model file. Microphone recording uses PipeWire’s `pw-record` or ALSA’s `arecord`. These optional dependencies are separate from the release. By default the client looks for `whisper` on PATH and `$XDG_CACHE_HOME/whisper/base.pt` (usually `~/.cache/whisper/base.pt`).

To use whisper.cpp, set absolute paths in `$XDG_CONFIG_HOME/codex-native/dictation.json` (usually `~/.config/codex-native/dictation.json`). Use a trusted local executable. A `.bin` model selects whisper.cpp and a `.pt` model selects the Python Whisper CLI. The client does not download a model.

```json
{
  "whisper": "/opt/whisper/bin/whisper-cli",
  "model": "/opt/whisper/models/ggml-base.bin"
}
```

### Save and reuse prompts

Press **F6** in Codex or ChatGPT, or type **/prompts** in Codex. Choose **From draft** to start with your message text or **+ New** for a blank prompt. Give it a name and press **Ctrl S** to save. File attachments, skills and plan settings stay in the composer.

Search names and text, select a prompt and press **Enter** to append it to the current draft. **Ctrl Z** undoes the insertion. You can edit, steer, queue or send the result yourself.

![Two reusable prompts in a searchable local library](screenshots/prompts.png)

Write `{{topic}}` anywhere you want a fill-in field. Using the same name twice repeats the answer. Press **Ctrl Enter** to insert the filled prompt, or **As written** to preserve the braces. The library stores the template. Filled text becomes part of the ordinary draft, including local autosave when enabled.

![A field guide template with two fields and a live preview](screenshots/prompt-fields.png)

For a verified Codex account and workspace, the library is a local plain text JSON file with private permissions under `$XDG_STATE_HOME/codex-native/prompts`. Avoid saving secrets. Without both identifiers the window keeps the library in memory until you quit or switch accounts. Save up to 128 prompts, 64 KiB each and 1 MiB total. The form handles up to 12 distinct field names. Templates with more insert as plain text.

### Adjust chat text

Use **Ctrl +** and **Ctrl −** or hold **Ctrl** and scroll in the chat. **Ctrl 0** restores 15 px. You can also choose a size from 12 to 24 px under **Settings → App → Chat text**. The client remembers the setting across restarts.

Messages, code, tables, questions and the composer reflow together. If you have scrolled up, the view keeps your place in the conversation. At the bottom it continues following replies. PDF and image previews have their own zoom.

![Enlarged text, table and code in an 850 × 565 chat window](screenshots/text-size.png)

### Search actions

Press **F1** or **Ctrl .** to find an action by title, slash command or shortcut. Try `usage`, `/tasks` or `Ctrl Shift D`. Choose a result with the arrow keys and press Enter, or click it. Esc returns to your draft. **Ctrl Tab** switches between actions and a read-only shortcut guide. You can open tools while a task runs without typing over your message.

![Action search and shortcuts on a laptop](screenshots/actions.png)

### Changing models

Press **Ctrl Shift I** to search the models your server offers and see their reasoning options. When idle, **Save** sets the defaults for future messages and remembers them across restarts.

While a local task is running, choose **Model → Apply to turn**. You can also change just the reasoning level. If the server accepts the change, **Model •** and `/status` show the override. It takes effect on the next model call in this turn. A call already underway finishes normally. Your saved settings and queued messages stay as they were. A task may finish before it needs another call. Availability depends on server support and the selected models. Remote turns, reviews and context compaction have no live picker.

![Changing reasoning for the current turn on a laptop](screenshots/model.png)

## Tabs and windows

Open a second tab with **Ctrl T**. Each tab keeps its draft, attachments, model, reasoning level and review choice. Middle-click a conversation in Recent to open it in a tab. **Ctrl Tab** moves forward and **Ctrl Shift Tab** moves back. **Ctrl 1** through **Ctrl 8** select a tab by position. **Ctrl 9** jumps to the last tab. Scroll the tab row sideways when it fills up. The row disappears when only one chat is open.

![Three chats with independent drafts on an 850 × 565 display](screenshots/tabs.png)

Drag a tab along the row to reorder it. Drag it out to make a separate window. Drag the single tab back onto the main strip to reattach it. The light marker shows where the tab will land, even in a scrolled row. **Detach**, **Dock** and **Ctrl Shift W** work even when a window manager intercepts a drag. Closing the detached window docks its chat. Each detached window holds one conversation. The sidebar, app settings and workspace panels stay in the main window.

![Insertion marker between Gamma and Epsilon on a scrolled tab row](screenshots/tab-drop.png)

![Two running tasks with a question in the detached window](screenshots/tab-windows.png)

Press **F10**, use the down arrow on the tab strip or type **/tabs**. Search by title, product and status together. For example, `closed chatgpt draft` finds unsent ChatGPT messages in recently closed tabs. Use ↑ and ↓ and press Enter to select a result. Selecting a detached tab raises its window.

![Search tabs with Codex and ChatGPT drafts, a detached window and a closed draft](screenshots/search-tabs.png)

Click × or middle-click a tab to close it. **Alt Shift T** reopens the most recently closed tab near its old position. The list remembers up to 32 closed tabs in this window. With [autosave](#autosave-and-recovery) on, closing a tab keeps its draft. After restarting, find it with **Ctrl Shift D**. With autosave off, the app asks before discarding an idle draft.

Closing a running task's tab leaves it in Recent. Press **Stop** in that chat to interrupt it. **Ctrl W** still closes a Canvas document when Canvas has focus. Tab arrangements last until you quit.

## Managing work

Start a task, press **Ctrl N**, and send another request while the first one runs. Both Codex chats use the same local server. Each keeps its own answers, approval requests, queue, browser and limits. The composer’s **Stop** targets the current chat. The window asks before quitting with unfinished work.

![Two running tasks with a third completed chat marked orange](screenshots/tasks.png)

Click **Recent ▾** to filter the sidebar by **Unread**, **Pinned**, **Needs you**, **Running**, **Drafts**, **Codex** or **ChatGPT**. Keep the title search active to narrow the results. **Needs you** includes questions, approvals, deferred decisions, interrupted chats and paused queues. The number beside the filter counts matching chats in the loaded list. Use **Show more** to check older chats, or × to clear the filter.

![Filtering the recent chat list](screenshots/recent-filters.png)

Press **F8** or choose **••• → Select chats** to work on several conversations in the current list. For example, filter Recent to **Unread**, choose **Mark read** and click **Select shown**. Use **Review** to see every selection, including any you checked before changing the search inside this window. Confirm to apply the changes. Read markers for ChatGPT and older Codex servers last for this session.

![Six unread conversations selected for marking as read](screenshots/select-chats.png)

Choose **Archive** to move saved Codex chats or open the archive first for **Restore**. Chats with active tasks or drafts are unavailable. The app checks each chat again before moving it and skips chats whose title, folder, timestamp or status changed. **Stop** prevents the next change. An operation already sent can still finish. Refresh the list before retrying an unconfirmed change.

Open **Tasks** with **Ctrl Shift K**, `/tasks`, or **Recent → ••• → Tasks**. It lists open Codex chats in this window and unread results in the loaded history, including ChatGPT. **Needs you** puts live questions and approvals first, followed by deferred decisions, interrupted chats and paused queues. A running task can also be unread. Type a title, model or status and press Enter to visit the first match. Opening the list keeps unread marks intact.

![Tasks with a waiting question, an active chat and an unread result](screenshots/task-overview.png)

Choose **Message** next to a running local Codex turn. **Enter** steers it now, **Ctrl Enter** queues a follow-up and **Shift Enter** starts a new line. This text box leaves both chats’ drafts and attachments alone. If Codex needs a decision, you can queue a message or open the chat to answer. If the turn ends while you type, you can copy your text. It won’t go to the next turn.

![Sending a correction to a running task without switching conversations](screenshots/task-message.png)

To stop a background turn, choose **Stop** beside its title, then **Stop turn**. This pauses its queue and leaves your current chat in place. If that turn ends while you decide, the confirmation expires. A follow-up requires a fresh confirmation.

**Ctrl Shift Q** or `/queue` opens the current chat’s message queue. Select a follow-up to edit, move, remove or send it. While the task runs, **Pause** holds the queue without interrupting the current turn. Adding another follow-up keeps the queue paused. **Resume** allows automatic delivery after the turn succeeds. When the chat is idle, **Run one** sends only the selected message and leaves the rest paused. **Start** sends your selection first and then continues in order.

![A paused queue with one file attachment and four follow-ups](screenshots/queue.png)

In an existing Codex chat, open the queue and choose **+ Add** or press **Ctrl N** inside the queue. Type a message and press **Ctrl Enter** to add it without sending anything. You can build a paused queue before starting work. If the queue is already running, pause it first.

![Choosing one message from a restored queue of three](screenshots/saved-queue.png)

**Save** (**Ctrl S**) stores a reusable copy of this chat’s paused text queue. Open the same chat and choose **Load** (**Ctrl L**) with an empty queue to restore it paused. Review the messages before you start. Sending or editing a message leaves the saved copy unchanged. **Replace** updates it. The trash icon in the header erases the copy and keeps the open queue.

Saving requires a verified ChatGPT account and workspace. Copies contain plain text, including any sensitive details, in owner-only files under `$XDG_STATE_HOME/codex-native/queues`. Each chat can save up to 64 messages of 256 KiB each, with a total limit of 2 MiB. Queues with files, skill chips or linked mentions stay in memory. Loading a copy grants no browser permissions.

### Server queue

Open **Server** in the queue window or type **/serverqueue** in a saved Codex chat. This shows pending messages already held by the Codex server. Your local follow-ups stay in this app so that Pause and chat limits still work.

![A server queue with six pending messages and controls to copy, reorder, edit or remove them](screenshots/server-queue.png)

Codex can start pending messages when it resumes a saved chat. Before sending from an unattached chat, the client checks the queue. If there are earlier messages, review them first. Let them finish in the originating client, or copy and remove any you want to send separately. Send your draft again when the queue is empty. Opening the list never starts it. Older servers without this method keep their usual resume behavior.

You can reorder entries and copy, edit or remove plain text. Messages with attachments or other structured content keep their original inputs. A partial list of more than 64 entries is read-only. The app checks for changes immediately before writing. The server has no atomic version check, so avoid simultaneous edits from other devices.

### Switching tasks and drafts

- [**Other chats**](screenshots/switcher.png) in the title bar lists background tasks. The count button works with the sidebar folded away. Select a task or use **Ctrl Tab**. **Answer** means a question is waiting. **Review** means a decision is available.
- [**Unsent drafts**](screenshots/drafts.png) lists the Codex and ChatGPT drafts in this window. Press **Ctrl Shift D** or use the menu beside Recent. Select a row to restore the text, selection, attachments and Plan choice without sending anything. The client checks local attachments for changes before sending. Parked drafts share a 128 MiB limit in memory. [Autosave](#autosave-and-recovery) saves drafts before you quit or switch accounts. The window warns before quitting with unfinished work or drafts it could not save.
- **Prompt history** lets you reuse your text from this chat. Press ↑ in an empty composer or Alt ↑ with a draft. Browse with Alt ↑ and Alt ↓. Esc restores the draft and its selection until you edit the recalled text. Recall uses up to 100 loaded prompts per chat within 1 MiB. It neither resends a message nor reattaches old files.
- **Pin** a Codex or ChatGPT conversation from its ⋮ menu or by right-clicking. Pinned conversations appear above Recent and still follow search. With a known ChatGPT user and workspace, the client stores Codex IDs and hashed ChatGPT IDs under `$XDG_STATE_HOME/codex-native/pins`. Otherwise pins last for this session. A pinned ChatGPT conversation needs a matching title source.
- **Steer** sends a change of direction to the running Codex turn. **Queue** saves a separate follow-up until that turn succeeds. Select the queued text to edit it, use the arrows to reorder it, or remove it. [**Steer now**](screenshots/steer.png) sends just the selected follow-up to the current turn and leaves your composer draft alone. If delivery is uncertain, check the chat before retrying. Stop, an unconfirmed steer, a failure or either usage limit pauses automatic sending. Use **Start** to resume. The live queue belongs to this window. Only text copies that you explicitly save survive a restart.
- **Right-click** a Codex row or open its ⋮ menu to rename it, archive it, or copy its ID and available paths. Use the archive icon beside Recent to find and restore archived conversations. Finish active work and send or clear any draft before archiving.
- **Branch into new chat** copies an idle Codex conversation through the server. Give the branch a name, then continue from its saved history. It opens read-only with Browser off. Branching sends no prompt and leaves drafts in the original chat. Both chats share the same folder and files.
- [**Orange rows**](screenshots/unread.png) flag unread results. Bring the conversation into view and return to the latest message to clear the marker. When available, Codex supplies revisioned read state. A local marker for other completions contains no message text.
- Right-click a conversation to [**Mark as unread** or **Mark as read**](screenshots/mark.png). You can leave the open chat orange as a reminder until you reopen it. Codex syncs manual changes when the server supports read state. For ChatGPT and older servers, manual changes last for this session.
- **Settings → App** controls notifications for questions, manual approvals, completed tasks, failures, disconnects during work and limits. Background-only mode still alerts you about other chats and about the current chat when a full-width preview or expanded draft covers it. A completed result stays unread until you can see the latest message. Notifications omit prompts, commands and filenames. Click an alert to open its conversation, even if a search hides the row. Opening a desktop alert requires an open client and a Linux notification service that supports actions. Window focus also depends on the compositor.
- When no notification service is available, a [**clickable banner**](screenshots/question-banner.png) appears for seven seconds below the title bar while the app is active. **Open** goes to the chat. The question or permission waits for your decision. **Activity** shows all recent alerts. Dismissing a banner keeps the draft and unread marker.
- When the app is in the background on **Hyprland** without a notification service, the app uses `hyprctl notify` to show the type of alert and the shortcut for Activity. Press **Ctrl Shift X** in Codex Native to find the conversation. Both fallbacks respect per-chat muting and notification settings.

### Follow the current turn

Click the timer in the footer, press **F4** or type **/progress** in a Codex chat. The timer starts when this client observes the turn starting. The step count comes from the plan Codex reports. Some turns have no checklist.

The panel follows plan revisions and shows the latest 40 tool calls and automatic reviews, newest first. **View question** returns you to the answer field. **View request** takes you back to the chat to review a permission. Press **Esc** to close the panel. **F4** can reopen the last turn’s summary while the chat stays open. It lives in memory and clears when the page closes. A completed turn can still show unfinished steps in its last reported plan.

![A live Codex turn with a four-step plan and recent tool activity](screenshots/turn-progress.png)

### Return to a conversation

Use **Alt ←** and **Alt →** or the arrows in the title bar to retrace your visits to Codex, ChatGPT and New chat. Opening a different chat starts a new path forward. When a question has focus, Alt and the arrow keys switch between questions. **Ctrl Tab** cycles through the tab row when multiple tabs are open. Otherwise it cycles through open tasks.

You can return to a conversation while a sidebar filter hides it. Unsent drafts and running tasks stay with their chats. If you scrolled up in a saved Codex chat, the client tries to restore the visible message, looking up to four additional pages back. A missing message falls back to the latest reply. The window remembers up to 64 visits in each direction and clears them when accounts change.

![Returning to an earlier chapter with the draft restored and new results still orange](screenshots/visits.png)

**Last chat** on the New chat screen returns to the previous Codex conversation. To use it after a restart, turn on **Settings → Workspace storage → Remember last Codex chat** and save. You’ll still start on New chat. Click **Last chat** or press **Alt ←** to go back. Opening an earlier message keeps later results orange until you reach them.

![Last chat beside the Codex and ChatGPT toggle on an 850 × 565 screen](screenshots/last-chat.png)

This option starts off and requires a verified ChatGPT user and workspace. On a normal close the app saves one Codex thread ID, a hashed message reference and scroll measurements under `$XDG_STATE_HOME/codex-native/last-chat`. Turning the option off deletes that saved visit. Draft recovery is a separate choice. No messages, file paths or ChatGPT conversations go into the saved visit.

### Bookmark a reply

Click the bookmark icon below a Codex reply or plan. Edit the suggested label and press **Enter** to save. Press **F9** or type **/bookmarks** to search labels and loaded chat titles. Use **↑** and **↓** to select a result, then **Enter** to open the original reply. **Edit** lets you rename the bookmark or remove it without deleting the message.

![A bookmarked reply highlighted after returning from another chat](screenshots/bookmark.png)

Opening a bookmark does not send a prompt. The app looks up the original message by its identifiers, even when replies have identical text. It can load up to 15 additional pages of older turns while idle. For an older reply, load earlier messages and try again. Restore archived chats first.

With a verified ChatGPT user and workspace, the app keeps up to 256 labels and local references in `$XDG_STATE_HOME/codex-native/bookmarks`. Check the suggested label before saving, since it can include text from the reply. Without a verified identity, bookmarks last for this window. This feature covers Codex conversations.

### Revisit alerts

In **Settings → App**, pause notifications for 15 minutes or 1, 4 or 8 hours. Enable **Allow questions and requests during a pause** to let those alerts through, subject to your category, background and mute settings. The pause applies across local windows, survives a restart and ends at the displayed time or when you choose **Resume now**. New alerts still appear in Activity, unread chats stay orange and old alerts are never replayed.

![Pausing notifications with an exception for questions and permission requests](screenshots/pause-alerts.png)

To silence desktop banners from a single conversation, right-click its row or open **⋮ → Mute chat**. The crossed-out bell marks a muted chat. Choose **Unmute chat** to restore its banners. For the open conversation you can also press **F1** and type `mute`. Unread results still turn orange, and the requests remain in Activity.

![A muted conversation with an unread result and the Unmute chat action](screenshots/mute.png)

With a verified account and workspace, the preference survives a restart. The client stores empty files with hashed names under `$XDG_STATE_HOME/codex-native/muted`. Otherwise the choice lasts for the session. Muting applies to this client and leaves the server’s read state alone.

Press **Ctrl Shift X** or type `/activity` to see the last 100 alerts in this window. **By chat** shows the newest matching alert and count for each conversation. **Unread** follows the orange markers in Recent. **Issues** collects failures, denied requests, disconnects, blocked goals and usage limits. The **Questions** and **Permissions** filters still find earlier requests after the chat has a result.

Use **Ctrl F** to search by service, title or event. Move with the arrow keys or **Page Up** and **Page Down**, then press **Enter** to open the chat. A question that still needs an answer gets focus. Opening an alert never submits an answer or approves a request.

Activity works even with desktop banners turned off. It clears when you switch accounts or close the window. **Clear list** leaves orange unread markers and pending decisions in place.

![Activity grouped by conversation with the selected chat highlighted](screenshots/grouped-alerts.png)

### Autosave and recovery

**Autosave is on by default for Codex and ChatGPT.** It includes new chats, detached windows and drafts parked when you change modes. Spaces and empty lines alone don't count as drafts. Closing the main window saves immediately. If all drafts were saved and no work is running, the window closes without a prompt.

Reopen a Codex thread to get its draft back. Press **Ctrl Shift D** to view, copy, restore or delete saved drafts, including new chats and ChatGPT drafts. **Restore** uses an empty composer in the same mode or opens a separate tab. Check the destination before pressing Send. Recovery never sends a message.

A saved file reference needs a check before use. Click the attachment and choose **Check file**. If the file changed or went missing, remove the reference and choose the file again. Small pasted PNGs can be restored directly.

![Two Codex drafts and a ChatGPT draft after restarting](screenshots/recovery.png)

[See a restored file waiting for review](screenshots/draft-attachment.png).

**Storage and privacy.** The app writes unencrypted JSON to an owner-only file under `$XDG_STATE_HOME/codex-native/drafts` (usually `~/.local/state`). This can include sensitive text, attached plans, Codex thread IDs, paths, file metadata and pasted images. ChatGPT drafts share the current Codex profile's storage, independently of any website login. Verified accounts are separated by user and workspace. Local and API profiles have separate stores per Codex home. One app instance can save to each store at a time. **Ctrl Shift D → Turn off** asks before deleting the saved copies and remembers that choice. Open drafts stay in memory.

The app saves about 450 ms after editing. An abrupt shutdown can lose recent changes. Limits are 256 drafts, 2 MiB of text and plan per draft, 16 MiB of text overall, 1 MiB of pasted PNGs per draft and 32 MiB for the file. Extracted document contents, skill and app references, queued messages and project settings are outside this snapshot. If part of a draft cannot be saved, check **Review drafts** before quitting.

### Organize chats into sections

Press **Ctrl Shift O** or open **Sections** beside Recent. Choose a section to filter the sidebar, then search titles within it. **Unfiled** shows Codex chats outside any section. Select **All chats** or the × beside the filter to return to the combined Codex and ChatGPT list.

Enter a name and choose **Create**. To organize a conversation, right-click its row and choose **Move to section**. In a section with an empty search field, **Move to top** changes its saved order. Rename with the pencil or use the trash button and confirm to remove a custom section. Its chats become unfiled. None of these operations moves the files or changes the chat folder.

![Sections in a disposable Codex profile](screenshots/sections.png)

The Codex app server stores section membership and ordering. The filter belongs to the current window. The server's **Pinned** section is separate from **Pin chat**, which sorts favorites in this client's combined history. ChatGPT conversations stay in All chats.

### Export saved conversations

Open **Recent → ••• → Export chat to Markdown or PDF** or search for **Export** with F1. Review the text, then choose **Copy** for Markdown on the clipboard, **Save MD** for a text file or **Save PDF** for a searchable A4 document.

For an excerpt, enter the first and last **turn** in Codex or **message** in ChatGPT, counting from 1. Both endpoints are included. You can also highlight text in the preview and choose **Keep turns** or **Keep messages**. This includes the full turns or messages touched by your selection. Review the updated preview before copying or saving. **All** brings the full conversation back. The size limits below apply before selecting a range.

![Exporting turns two through four, with tool details excluded](screenshots/export-range.png)

The client lays out the PDF locally using Cairo and Pango. It numbers the pages and styles headings, prompts and code. Links stay as text. Some Markdown formatting stays literal. PDF export supports up to 1,000 pages, 32 MiB of output and 64 KiB per input line.

For an idle Codex chat you can also use **/export**. The client requests saved turns, including older pages you have not scrolled to, up to 10,000 turns or 8 MiB. Drafts, hidden records and native attachment payloads are omitted. Tool details are off by default. Review the text for private information before sharing it, particularly if you include commands, paths and output.

![Codex export with a searchable PDF saved from the preview](screenshots/export.png)

For ChatGPT, export uses the visible messages in your imported conversation branch or the copy already loaded in this session. It includes earlier messages outside the current view, up to 10,000 messages or 8 MiB. A session copy can be incomplete. The preview identifies the source. Drafts, hidden messages, images and file attachments stay out of the export. A title alone contains no messages to export.

![Local ChatGPT export with 70 messages in the Markdown preview](screenshots/chatgpt-export.png)

### Recover from a disconnect

If the local Codex process exits, use **Reconnect** or **Ctrl Shift L**. The client starts a fresh process and checks the account before fetching history. It keeps drafts for the same account, drops stale approval requests and pauses the queue. It never automatically repeats an interrupted request.

In an [interrupted chat](screenshots/reconnect.png), choose **Reload messages** to replace the transcript with saved turns. An empty or failed reload keeps the current messages. The × keeps the current view. Check what finished before sending a new message or restarting a queue. If the task had no saved ID, check Recent first.

### Quote a message

Select text in a message, table cell or code block and press **Ctrl R** or right-click and choose **Quote selection in reply**. **Quote** below a reply appends the entire reply with its Markdown. Each line starts with `>`. Keep typing below it or undo the addition with **Ctrl Z**. Existing draft text and attachments stay in place. Quoting never sends or steers a turn. A single quote can include up to 64 KiB.

![A selected code passage quoted after an existing draft](screenshots/quote.png)

In Canvas or a text preview, select a passage and choose **Quote** or press **Ctrl R**. The draft includes the document name and, where available, the language, line numbers or selected spreadsheet range. A table selection uses tab-separated text. On a small screen the preview steps aside so you can continue writing. **Ctrl A** selects the whole source before quoting. The 64 KiB limit includes the reference.

![Quoting selected Rust lines from Preview into a draft with an attachment](screenshots/preview-quote.png)

### Edit or branch from a message

Select the pencil beside your message to start a new chat just before that turn. Change the text in the new composer, reattach any files you still want, and press **Send**. Only the plain text is copied. The original conversation and its draft stay intact. If you edit the very first turn, the empty branch stays in Recent while its draft is in this window.

Choose **Branch here** under a reply to include the whole turn in the new chat. Both actions use the server’s saved turn history. The two chats share files, so branching cannot undo edits on disk.

![Pencils on user messages and Branch here below each reply on a laptop](screenshots/branches.png)

### Find text

Use **Ctrl Shift N** in a Codex or ChatGPT transcript, or type `/jump` in Codex, to search your own loaded messages and attachment names. Each result points to its original bubble, even when two prompts are identical. Use ↑ or ↓ and Enter to jump, or choose **Latest** to return to the bottom. To search further back, load earlier messages and reopen the picker.

![Choosing between matching messages in a conversation](screenshots/jump.png)

![Find matches in messages and code](screenshots/search.png)

Use **Ctrl Shift F** or the magnifying glass in the sidebar to search message text. Enter a phrase and press Enter. Use Page Up and Page Down to browse results, then the arrow keys and Enter to open a chat. The dialog starts with the current chat’s source. Use the selector or **Ctrl Tab** to change it. Switching clears the query. The client keeps no separate search index.

- **Codex** uses the server’s `thread/search` for the current account’s unarchived chats. It requires a compatible backend.
- **ChatGPT** searches user and assistant messages from imported conversations and chats already loaded into this session. Title-only entries have no message text to search. Each result represents one message. **Alt Enter** previews its text. Press **Enter** to open the message in context and load earlier or newer messages as needed. Matching happens locally. Search does not open a browser or submit the query to Codex.

![Local ChatGPT search results from a sample import](screenshots/local-search.png)

![Search results with highlighted phrases in Codex history](screenshots/messages.png)

For Codex results, choose **Matches** or press **Alt Enter** to list individual occurrences in a selected chat. The list includes both your messages and Codex replies. Browse with Page Up and Page Down. Select **Preview** or press **Alt Enter** again to read an excerpt of that exact saved message without opening the chat or marking it read. Esc returns to the previous list and selection.

![Occurrences of the same term in a Codex conversation](screenshots/matches.png)

**Enter** opens the conversation with **Find** set to your phrase. Choosing an occurrence targets that turn, message and match within the message. Opening a chat directly from the first list instead highlights the first rendered match. The client automatically checks up to two more pages of older turns. Select **Earlier** to look further back. Markdown formatting can hide the literal source text in the rendered view. Preview still shows the source excerpt when available.

## Persistent goals

Open the flag in the title bar or type `/goal check the tests and fix any failures`. Review the objective, access and optional token budget. Choose **Save paused** to keep it for later or **Start goal** to let Codex work across turns in Default mode. Unsent text and attachments stay in the composer. Goals require a Codex server with thread goal support.

![Goal editor with the objective and token budget](screenshots/goals.png)

The flag and the goal summary show the current state. Open the editor to see elapsed time and tokens used. **Pause** or **Stop** interrupts local work and keeps the objective. While paused you can revise it, change the budget or clear the goal with a second click. Clearing removes the objective and its counters while keeping the files and conversation. Resuming keeps the current token count. After reopening a saved active goal, choose **Resume here** to continue with the current chat settings.

Keep the client open. The server tracks goal tokens separately from [chat budgets](#usage-and-chat-budgets). Leave the goal budget blank to remove it. A local chat limit pauses the goal and applies your selected stop behavior. In-flight calls can take usage past a threshold. With alerts enabled, the client reports completion, blocks and limits without notifying you after every intermediate turn.

## Commands and questions

Type `/` at the start of an idle Codex message. Filter by typing more letters. Choose with ↑ or ↓ and Enter, or click a command. Tab completes the name so you can keep typing. Esc hides the menu. The list scrolls with the selection and fits above the composer.

![Command menu in the laptop layout](screenshots/commands.png)

| Command | Result |
| --- | --- |
| `/plan` or `/plan design the migration` | Select the Codex Plan preset, optionally sending the task in the same step |
| `/default` or `/default start the migration` | Switch back to Default |
| `/dictate` | Open local recording and transcription without starting the microphone |
| `/model` | Choose saved defaults or change the current turn’s model and reasoning |
| `/goal` or `/goal prepare the release` | Open the goal editor and review the objective before starting |
| `/review` or `/review check the parser` | Choose the scope of an inline code review |
| `/usage` | View the account’s daily token chart and the open chat’s usage estimates |
| `/resources` | List MCP resources and preview selected text |
| `/status` | Inspect the folder, model, reasoning, permissions, token counts, account allowance and chat limits |
| `/diff` | Open the most recent available patch in the loaded conversation |
| `/changes` | Browse staged, unstaged and untracked files in the current Git working tree |
| `/worktrees` | Start a chat in another checkout or create a local branch and linked checkout |
| `/tasks` | View waiting, running and unread chats |
| `/manage` | Select several chats to mark read or unread, archive or restore |
| `/queue` | Pause, resume or rearrange this chat’s follow-ups |
| `/serverqueue` | Inspect messages pending on the Codex server |
| `/tabs` | Find a tab, raise a detached window or reopen a closed chat |
| `/bookmarks` | Find a saved Codex reply and open it in context |
| `/jump` | Find one of your messages in the current transcript |
| `/agents` | Check agents spawned directly by this chat and inspect their saved messages |
| `/memory` | Show memory status or change whether this chat can contribute to memory |
| `/files` | Browse the current chat folder |
| `/artifacts` | Search file cards in loaded messages and save one or more files |
| `/activity` | Revisit questions, permissions and task results |
| `/approvals` | Review requests and Auto review decisions in the current Codex chat |
| `/progress` | See elapsed time, the latest checklist and recent tools for the current Codex turn |
| `/actions` | Search actions or view keyboard shortcuts |
| `/drafts` | Open unsent drafts and autosave settings |
| `/prompts` | Save and reuse message text and fill-in templates |
| `/sections` | Manage Codex chat sections or filter Recent |
| `/export` | Preview a saved Codex conversation and save Markdown or PDF |
| `/skills` | Choose an enabled Codex skill for this message |
| `/skillslist` | Search installed skills, attach one, or change which skills Codex can use |
| `/mcp` | Search MCP servers and their tools |
| `/apps` | Browse installed apps and mention one in a draft |
| `/plugins` | Find installed plugins and attach an enabled skill |
| `/terminal` | Open an interactive Bash terminal in the chat folder |
| `/terminals` | List this chat’s background commands and stop one if needed |
| `/fork` | Branch the open conversation into a new chat |
| `/compact` | Ask the server to summarize the conversation context, including after reopening a chat |
| `/new` or `/clear` | Start a new chat and keep the old conversation in history |
| `/help` | Show the command list |

**Plan** also works from the composer button. On a proposed plan, choose **Use in new chat** to attach it to a new draft in the same folder. Review the folder and access, add optional directions or files, then press **Send**. Only then does the app ask the server to prepare the plan for a fresh thread. **View** opens a separate copy in Canvas. Editing that copy leaves the attachment unchanged.

The status dialog separates total chat tokens from the last model call. It shows live readings from this page when supplied by the server. A reopened chat may have no reading until its next turn.

Codex questions appear above the composer. Press **Ctrl Shift A** to focus the answer field. Click a suggestion, use **Alt 1–9** or type your own response. **Shift Enter** adds a line. You can paste several lines as one answer. Masked answers stay on one line and remain hidden in review.

For grouped questions, use the arrows or **Alt ← / →** to move between answers. **Enter** advances and submits on the last page when every answer is ready. To check the group first, choose **Review** or press **Alt R**. Select a row to edit it or press **Esc** to return. **Send all** submits the group together. **Skip all** returns no answers.

Required questions wait for a decision. Untouched optional questions time out after 30 seconds. Interacting with an answer cancels that timer. The question form leaves the composer draft alone. Use the official sign-in screen for credentials.

![Plan mode with a selected answer](screenshots/questions.png)

![Reviewing three answers before sending from a compact Plan chat](screenshots/question-review.png)

Connected MCP tools can ask for text, numbers, yes or no, or one or more choices. Check the server name and the filled fields before choosing **Accept**. Only **Accept** sends the values. **Decline** and **Cancel** return a decision without answers. An untouched form cancels after 30 seconds. Once you edit it, the timer allows five minutes of inactivity. Unsupported forms, URL requests and detected credential requests are canceled. Never enter secrets into a tool form.

## Tools and background terminals

Select **Inspect** on the agent row in a conversation or press **Ctrl Shift B** to see tasks delegated directly by this chat. Select **Messages** to read an agent’s saved turns, newest first. **Next** shows older turns. Press **F5** for a fresh snapshot. A running agent may have no saved reply yet. Inspection leaves the agent and your main chat running, preserves your draft and sends no new prompt. Known child completions are grouped under the parent task so they don’t each trigger a separate task-completed notification.

![A delegated task and reply in the agent window](screenshots/agents.png)

Expand a group of tools in the conversation to see web searches, MCP progress, durations and failures. Select **Sources** to review up to eight links before opening one in your browser. **Show text** and **Show error** reveal available text output. Folding the group hides it again. **Ctrl F** searches retained visible text and web results. Tool arguments, app metadata and binary or structured responses are omitted.

![Search results and a tool response in a compact chat](screenshots/activity.png)

Press **Ctrl Shift M** to keep your draft open while you search tool names and descriptions. Choose a server and select a tool to insert its qualified name at the cursor. **Apps** shows the installed connector snapshot that Codex reports. **Mention** adds a visible reference and a removable app chip. Selecting a specific app tool also inserts its name. You can edit the text and remove the chip separately. The picker never runs the selected tool or sends a message.

![Searching server tools in the native client](screenshots/tools.png)

Choose [**Resources**](screenshots/resources.png) or type `/resources` to browse the MCP servers’ resource catalogs. Search by name, description or URI. The client requests content from the selected server only when you choose **Read**. Templates are listed for reference. It checks the first 64 response parts and shows up to 64 KiB of plain text for the selected URI, excluding binary data and metadata. **Copy text** puts the preview on your clipboard. The preview stays out of the conversation.

![Reading an MCP text resource from an isolated local server](screenshots/resource.png)

Select **Plugins** or type `/plugins` to browse installed plugins. Filter by plugin, skill or description. Choose an enabled skill to add it to the draft, then press **Send** when ready. Available skills depend on your chat folder. **Skills only** means the server returned plugin skills without their marketplace listing. The browser does not install plugins or change their settings.

![Searchable local plugin skills in the tools dialog](screenshots/plugins.png)

The browser uses the current session’s settings when the thread is attached. New and unloaded chats use the server-wide list. **Tools listed** means Codex returned a catalog without confirming a live connection. Refresh to read the list again. An installed app can be disabled or unavailable. The app list and tool information depend on your account, configuration and Codex version. [See the Apps tab](screenshots/apps.png).

Press **Ctrl Shift T** to see background commands that Codex still manages for this chat. Each row shows the command, folder and session ID, plus process statistics when available. Choose **Stop…** and confirm to stop that one session. The client rechecks its identity first. Running commands can survive a completed turn. An older chat with no session loaded here may have no accessible terminals.

![Two background commands, each with a separate Stop button](screenshots/terminals.png)

The commands `/activity`, `/actions`, `/drafts`, `/files`, `/mcp`, `/apps`, `/plugins`, `/sections`, `/agents`, `/changes`, `/worktrees`, `/memory`, `/skillslist`, `/terminal` and `/terminals` also work during a running Codex turn. Type the full command by itself and press Enter. Use the keyboard shortcuts to keep an existing draft.

### Workspace terminal

Press **Ctrl + backtick** or type `/terminal`, check the folder and access mode, then choose **Start**. In a new chat with no project, Start creates the automatic folder. Opening the panel alone creates nothing. The terminal runs Bash through the installed Codex app server. Typing in it sends no chat message and starts no model turn.

The shell starts without Bash profiles or a history file. Network access is off. The server applies **Read only** or **Workspace write** to the session. In write mode the requested writable folder is the chat folder. The terminal retains up to 5,000 lines of scrollback.

- **Ctrl C** interrupts a foreground command. **Ctrl D** at an empty prompt exits Bash.
- **Ctrl Shift C** copies the selection. **Ctrl Shift V** pastes.
- Use **Hide** to keep the session running. Each window has one shell. Switching chats or permissions keeps the running session in its original folder and mode. Stop it and reopen the terminal to switch.
- **Stop** and closing a live terminal ask for confirmation. Reconnecting never replays shell commands.

The optional terminal needs GTK 4 VTE (`libvte-2.91-gtk4.so.0`, package `vte4` on CachyOS), `/bin/bash`, `/usr/bin/script` from util-linux and an app server with interactive command support. Codex Native tries the system VTE library first and then `~/.local/lib/codex-native/`. Without VTE, chat and the background command list still work.

![Workspace terminal showing a local file in a read-only session](screenshots/terminal.png)

### Manage skills

Press **Ctrl Shift S** or type `/skillslist` to see the skills the server found for this folder and profile. Filter by **Enabled** or **Disabled**, use **Ctrl F** to search and **F5** to refresh. Choose an enabled skill to attach it to the current draft. Send when ready.

Check the skill path before confirming **Enable** or **Disable**. Changes apply to the shared Codex profile and can affect other clients. Codex Native checks the selected skill again before saving and verifies the effective setting afterwards. Disabling a skill leaves any existing draft attachment in place. Remove its chip separately.

![A disabled skill selected alongside a plugin skill and a project skill](screenshots/skill-manager.png)

### Chat memory

Press **Ctrl Shift Y** to see profile memory status. **Show** requests the selected summary for a loaded Codex chat. A missing summary can mean that memory is unavailable, disabled or empty. The server requires a started or resumed thread to read a summary. Opening this panel never resumes the chat.

**Allow** and **Exclude** ask for confirmation before changing whether this chat can contribute to future memory updates. The backend offers no current eligibility reading, so the panel only confirms changes it has sent. Excluding a chat leaves existing memories and the current conversation’s loaded context intact. Profile settings still apply.

![A selected memory summary from an isolated profile](screenshots/chat-memory.png)

## Work on a separate branch

Open **Worktrees** from Git changes, press **Ctrl T** there, or use **/worktrees** in a Git project. Select a checkout with **New chat** or **Use folder**. Nothing runs until you send a message. The original conversation keeps its draft. An existing unsent New chat draft or project must be cleared or used first.

![A separate checkout ready for a new chat](screenshots/worktrees.png)

To create a checkout, select **Workspace write** before sending in the source chat. In Worktrees, press **Ctrl N**, enter a new branch name and review the suggested sibling folder. The folder button lets you choose another parent. The destination must be new, outside existing checkouts and within an existing parent directory. Review the commit and location, then confirm **Create worktree**. Staged and unstaged edits stay in the original checkout. Creation is local. Use Git directly for removal, merging or pushing.

## Review changes and commands

Press **Ctrl Shift H** or type **/changes** to inspect the Git working tree containing this chat’s folder. Filter by path or group and select a file to see its current patch. A file with both staged and unstaged edits appears twice. Press **F5** to refresh. The view covers the whole working tree, including changes made outside Codex. Use `/diff` for the latest recorded chat patch.

![Git changes in the current working tree](screenshots/changes.png)

Choose **History** or press **Ctrl L** in Git changes to browse the latest 200 commits reachable from HEAD. Search subjects, authors, dates or hashes. Choose a commit and file to inspect its patch. **Copy hash** copies the full commit ID. **F5** reloads local history. Merge commits are compared with the first parent. A shallow checkout can lack the parent needed to show a patch.

![Inspecting the selected commit and its files in local Git history](screenshots/git-history.png)

Select an eligible file, choose **Stage** or **Unstage**, and review the confirmation. **Stage** replaces the staged version with the whole working file, including edits you previously left unstaged. **Unstage** removes all staged edits for that path. Unstaging a rename affects both paths. Working files and unrelated staged content stay in place. Staging leaves the branch history unchanged. If the branch, file or selected staging entry has changed, refresh and review it again.

To stage just part of a tracked text file, select the file and choose **Hunks…** or press **Ctrl H** in Git changes. Use **Alt ←** and **Alt →** to review one change at a time. Choose **Stage hunk** to put that change in the index, or open a staged file and choose **Unstage hunk** to take it back out. Other edits and working files stay intact. Refresh if the branch, file or staging entry changed during review.

![The second of two hunks selected for staging](screenshots/hunks.png)

Hunks are available for modified UTF-8 files with unchanged modes and an index version up to 2 MiB. New files, deletions, renames and patches that exceed the preview limits still use whole-file actions.

To create a local commit, open a repository root in **Workspace write**, choose **Commit…** and review the staged changes and author. Enter your message, then choose **Commit locally**. The client checks the branch, identity and staged patch again before calling Git. Unstaged edits remain in your working tree. Nothing is pushed.

![Reviewing a staged patch and commit message before a local commit](screenshots/commit.png)

For commits, use Git directly in repositories with active hooks, signing requirements, unsupported filters, linked worktrees or a merge or rebase in progress. The dialog requires a checked-out branch and configured identity. It handles up to 512 files, 50,000 lines, a 2 MiB staged patch, a 64 MiB index and an 8 KiB message. Renames appear as a deletion and an addition.

Git changes requires Git and coreutils. It skips submodule contents, limits snapshots to 10,000 entries and Git output to 2 MiB, and declines repositories with locally configured clean or process filters. Conflict entries, special files and unsupported attributes remain available for inspection only. The staging limit is 16 MiB per working file.

**Ctrl Shift R** or **/review** opens the code review picker. In a new chat without a project, choose a folder first. Select a target, check the project path and access level, then choose **Start review**. This asks the Codex server to run a review in the open conversation. Your unsent draft and files stay in the composer.

| Target | Scope |
| --- | --- |
| Changes | Staged, unstaged and untracked files |
| Branch | Differences from the selected base branch |
| Commit | Changes introduced by one of the last 100 commits on the current branch |
| Custom | Your review instructions, optionally supplied after `/review` |

The picker reads up to 1,000 local and remote-tracking refs using Git on this computer. It does not fetch from remotes. If Git data is unavailable, you can still give custom instructions. **Queue** adds a follow-up after a successful review. Codex disallows steering a running review. **Stop** interrupts the reviewer.

Click the file and line in a finding to jump to the highlighted source in Preview. Links refer to the current file on disk, which may have changed since the review.

![A review finding with the cited line highlighted in the source file](screenshots/code-review.png)

**Usage during reviews** depends on the server. The tested build did not send token counts during a review, so a local token limit can miss that work. The account allowance stopper still uses its separate reading. A detected limit interrupts the review immediately because the reviewer cannot receive a request to wrap up.

Select **Review changes** below a turn. Pick a file, jump between hunks with the arrows and toggle wrapping or patch headers. **Copy diff** copies the selected file. **Copy all** copies the whole patch. The viewer is read-only and never opens file paths from a patch.

### Comment on changed lines

Click a line or select a range in a Codex or Git diff. Choose **Comment**, right-click the selection, or press **Ctrl Shift M** with the diff focused. Check the filename, original and revised line numbers and the excerpt. Type your note and press **Ctrl Enter** to add it to the conversation draft. **Esc** cancels.

![Adding a note to two lines in a Codex diff on a laptop](screenshots/review-comment-laptop.png)

[See a comment on a Git diff with both old and new lines](screenshots/review-comment.png).

The draft keeps your existing text and attachments. Each comment appends an excerpt and a note in one undoable edit. You can add several before sending. On a narrow display the conversation preview returns to the composer. The Git window stays open so you can select the next change. Comments use the patch already on screen and leave the working tree and index untouched. Nothing goes to the agent until you send, steer or queue the draft.

Select up to 128 lines and 16 KiB within one hunk. The excerpt includes full source lines even if a long line was split for display. A deletion refers to its old line number and an addition to its new one. File headers, malformed hunks and incomplete ranges cannot be attached as comments. [Autosave](#autosave-and-recovery) includes the excerpt and note once you add them to your draft.

### Find text in a diff

Click the magnifier or press **Ctrl F** with the patch focused to search the selected file. **Enter** or **F3** advances to the next match, **Shift F3** goes back and **Esc** closes search. Search spans all pages and includes patch headers when **Headers** is on. The viewer shows up to 10,000 hits for a query of up to 512 characters.

**Alt ↑ / ↓** jumps between hunks and shows the old and new starting line numbers. **Alt Page Up / Page Down** steps through long patches, including changes within one large hunk. Pages hold up to 2,500 displayed lines or 192 KiB. Long lines can split for display. Copy preserves the original text.

![Finding a change on the second page of a large patch at 850 × 565](screenshots/patch-search.png)

![Two-file change with additions and deletions in the side preview](screenshots/review.png)

Live review uses the server’s combined diff when available. Reopened chats show the recorded edits in order, so repeated changes can count more than once. Patches over 2 MiB exceed the viewer limit. Use **Ctrl Shift H** to stage files. Reverting a patch still requires a separate tool.

Expand a command group to inspect the command, output, duration and exit status that Codex reported. **Ctrl F** searches retained output even inside a collapsed group. The client keeps up to the last 64 KiB per command and 1 MiB per group. It shows a progress checklist when the server sends plan steps. **Copy reply** copies a completed answer as Markdown.

![Expanded shell command with output and exit status](screenshots/log.png)

## Usage and chat budgets

Right-click the usage rail, select **Usage** in `/status`, or press **Ctrl Shift P** to open `/usage`. **Account** shows the allowance readings, the current chat’s stopper, token totals and daily activity. Hover over a bar or focus it and use ← →, Home or End. **Older** and **Newer** page through reported days using the same scale. Missing dates are omitted. Press **F5** for a fresh reading.

![Daily activity with a weekly stopper and remaining allowance](screenshots/usage.png)

**This chat** requests the saved Codex thread’s estimates and model breakdown. The server may report estimated credits, estimated USD or independent native dollar usage. These figures are separate. A dash means unavailable. Token counts are activity measurements and cannot predict a billing amount or the remaining account percentage. If the server does not supply this report, `/status` still shows the local token readings.

![Chat estimates by model and reasoning level](screenshots/usage-chat.png)

The **left edge** shows how much time remains until reset. The **right edge** shows how much allowance remains in the same window. Both bars drain from the top. Each dot marks ten percentage points. Hover over the left bar for the countdown and local reset time. If the server omits the duration or reset time, the bar stays unfilled.

Choose **Auto**, **Weekly** or **Short window** in [Settings → Chat budgets](screenshots/settings.png). Auto prefers the weekly window on Pro and the shorter window otherwise. A saved stopper keeps both bars on its window. Right-click either edge to see all reported windows.

Drag the right handle down from the current level to set the amount to **keep**. With 77% left, setting the stopper to 67% allows another 10 percentage points of shared usage. The orange marker stays at 67% as the bar falls. Type an exact floor in **Stop at % left**, or use arrow keys and Page Up or Page Down on the handle. Home, Delete or dragging to the bottom clears it. Esc cancels an active drag.

The optional **Token limit** in the same settings counts reported tokens for this chat separately. Zero disables it. The first limit reached triggers the selected behavior.

| On reaching the cap | Behavior |
| --- | --- |
| Stop immediately (default) | Interrupt the active local turn |
| Stop gracefully | Ask Codex to leave work safe and summarize. Interrupt after 60 seconds if necessary |
| Finish current step | Ask Codex to finish only the current step. Interrupt after 20 seconds if necessary |

The stopper follows the account window, so work in other chats can also trip it. The client checks incoming updates and refreshes the account reading every 15 seconds while a stopper is set. A failed refresh, a request unanswered for 15 seconds or a missing reading for the saved window triggers the selected stop behavior and blocks further local sends until a reading returns or you clear the stopper. A wrap-up already requested keeps its deadline if a reading recovers. Explicitly changing the budget can cancel the deadline.

Token tracking begins when enabled. Raising a cap keeps the count. Setting it to zero resets it. Without a baseline, the first reported model call starts the count. Floors, limits and counters persist per thread under `$XDG_STATE_HOME/codex-native/budgets`. Reports can lag, and an in-flight call or handoff may overshoot. This is a local stop control, so keep the window open. It cannot enforce a billing ceiling, control a separate client, stop phone-originated work or measure ChatGPT web chats.

![A per-chat budget selected on the right edge](screenshots/budget.png)

## ChatGPT and Codex history

Click the lever once or drag it past the center. It resists your pull, then snaps across while you’re still holding the mouse. Release early to spring back. A diagonal dither wipe carries the switch through the composer. Both drafts stay separate. The lever, headline and composer respect GTK’s animation preference.

![Dragging the product switch on an offscreen GTK desktop](screenshots/product-lever.gif)

![Vector icons and clipped attachment, browser and Plan buttons](screenshots/desktop-tools.png)

Use the switch in [New chat](screenshots/chatgpt.png). The recent list combines Codex threads and ChatGPT titles by date, with a different icon for each source. A matching local desktop catalog, when available, supplies ChatGPT titles through a read-only query scoped to the current user and workspace. It does not supply full message text.

- **••• → Import export** loads text from a [ChatGPT export](https://help.openai.com/en/articles/7260999-exporting-your-chatgpt-history-and-data) ZIP or conversations JSON. This lasts for the session and can be cleared from the same menu.
### Chat with your plan

From **New chat → ChatGPT → Use plan**, choose **Continue with ChatGPT**. Review the permissions in your system browser. When the client shows a model beside **Profile** or **Memory on**, close the browser. Choose a model and send a message. The Rust client streams the reply directly, with no background browser, API key or Codex task.

This experimental mode uses [Sign in with ChatGPT for open-source clients](https://developers.openai.com/siwc/token-sharing-open-source/sign-in). An eligible account and permission to use your plan are required. Requests may count against your plan or use credits. Review [Manage usage](https://chatgpt.com/settings/usage) before sending. The Codex task budget controls do not apply here.

- Click the **model name** beside **Manage usage** to choose a model and its reasoning level. The list comes from the signed-in account. **Model default** leaves the reasoning setting up to the service. When the service lists no levels, the selector is disabled.
- **Use for new chats** remembers the model and effort for this registration, even with local history off. Leave it unchecked to change only the current chat. **Apply** never sends a message.
- **Reconnect on startup with the Linux keyring** is off by default for new sign-ins. With a saved login, Codex Native reconnects in the background without opening a browser, switching the selected tab or sending a message. The keyring may ask to unlock. Only one window can use that saved login at a time. If you have several saved registrations from an older version, choose **Use plan → Use saved login** once to select the one to restore. Sign out to stop reconnecting.
- **Save local chats on this computer** is off by default. Turn it on at sign-in to keep completed turns. On your next launch, use the same registration with saving enabled. Open a chat in Recent to continue it. Saved chats keep their own model and reasoning choices. If a level disappears, the client uses the model default. If a model disappears, it shows the first model in the current list. Signing in or opening a saved chat does not submit its text.
- Each request includes the text of earlier turns in this local chat. OpenAI receives a [streaming Responses request](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference) with `store: false`. This mode has no tools.
- Chats appear in Recent alongside your other conversations. They do not sync with the ChatGPT website or mobile app. [The authorization does not grant access to personal conversations.](https://developers.openai.com/cookbook/articles/sign-in-with-chatgpt) Use **Website** for those.
- **Stop** ends local receipt and restores the draft. The server may finish the request. There is no automatic resend.
- **Partial reply** appears beside the paperclip if any text arrived before a stop or interruption. Open it to read the unfinished response and use **Copy reply**. **Close** keeps it available in the tab. **Discard** removes it and keeps your draft and attachments. Starting a new send, leaving that conversation or signing out also clears it.
- **Go offline** signs out and keeps loaded text in memory. **×** signs out and clears the in-memory copies. Reconnecting, changing the Codex account or quitting also clears memory. Saved files remain. With saving off, export anything you want to keep before leaving. Draft autosave is independent.
- To delete a local conversation, open it while signed in, click the trash icon and confirm. This removes its local file and its entry in Recent. Unsent text stays in the composer. To access saved chats for deletion, sign in with saving enabled.
- **Sign out** on the account picker removes the selected saved login without opening its chats. **Go offline** and **×** also sign out. The app attempts [remote revocation](https://developers.openai.com/siwc/token-sharing-open-source/profiles-and-sessions) and removes the local keyring entry. If removal is unconfirmed, check your keyring and disconnect the app in ChatGPT settings. Quitting normally leaves an opted-in login available.

#### Local personalization

Open **Profile** beside the model name. When memory is active the button reads **Memory on**.

- **Memory** accepts facts and preferences you enter or paste. Check **Use memory** and press **Apply** to include them as user context on subsequent sends in all chats on this registration. Unchecking the box pauses memory. **Clear** removes the text when applied. This feature has no automatic learning or access to the website’s saved memories.
- **Instructions** shows the exact [reply instructions](https://developers.openai.com/api/docs/guides/text) supplied by this client. The default is an original general conversation preset. Edit it, clear it to omit the field, or restore the preset. The website’s private instructions and Codex workspace instructions are separate.
- **Save both on this device** is off by default. Without it, changes last until disconnect or quit. With it, this registration keeps an unencrypted owner-only file under `$XDG_CONFIG_HOME/codex-native/chat-plan/profiles` even with chat history off. Uncheck it and apply to remove that file. The editor limits each field to 32 KiB.
- A change affects future requests. Earlier messages and replies can still contain facts you shared. Applying a profile never sends a request. The client checks for changes from other windows before sending.

![Profile editor with synthetic local notes](screenshots/chat-profile-memory.png)
![Editable instructions in direct plan mode](screenshots/chat-instructions.png)

![Model and reasoning in the native ChatGPT picker with an example catalog](screenshots/chat-plan-model.png)

![Returning to a synthetic account with Use saved login](screenshots/chat-plan-keyring.png)

**Keyring requirements.** Saving a login requires a working Secret Service, `/usr/bin/secret-tool` from libsecret and GNU `timeout`. The client stores only its own renewable grant and registration identity in the keyring. Access tokens stay in memory. There is no plaintext fallback. Use this option only on a trusted desktop. A temporary outage preserves the saved login. If the grant expires, approve a fresh sign-in for the same registration.

The private file `$XDG_CONFIG_HOME/codex-native/chat-plan/registrations.json` holds the host ID, issued client IDs, hashed account identifiers, preferences and a random identifier for each keyring item. It contains no tokens.

**Interrupted replies.** The app keeps incomplete text in memory only. It stays out of local history and future prompts. Check your draft before deciding whether to send it again. A new send may count toward your plan even if the previous reply was interrupted.

![A restored prompt and three attachments after a simulated connection loss](screenshots/chat-interrupted.png)

![Reading and copying an incomplete reply before retrying](screenshots/chat-partial.png)

**Attachments.** Click the paperclip, press **Ctrl O**, drop files or paste an image. Add a message and press **Send**. The client sends up to 10 files and 20 MiB in total. It checks files again before reading them. A missing, changed or unsupported file stops the whole batch. You can fix the draft and send it yourself.

- [Images](https://developers.openai.com/api/docs/guides/images-vision) use inline PNG, JPEG, WebP or GIF data. Use a still image.
- [Documents](https://developers.openai.com/api/docs/guides/file-inputs) include PDFs, Word documents, spreadsheets, presentations, ODT, RTF, CSV and TSV. UTF-8 notes and source code go in as text with their filenames, up to 1 MiB combined. Acceptance depends on the model and service.
- Attachments go with the current message only. Attach the file again if another turn needs to inspect it. Completed history keeps filenames. A reply can quote file content and that reply becomes part of the chat text. [Unsent drafts](#autosave-and-recovery) can separately retain paths and small pasted images.

![Attaching a PDF, PNG and text file on an 850 × 565 test display](screenshots/chat-plan-files.png)

**Local storage.** Saving creates unencrypted, owner-only JSON files under `$XDG_STATE_HOME/codex-native/chat-plan` (usually `~/.local/state`). Files contain message text, attachment names, model ID, optional reasoning level, timestamps and local identifiers. They are grouped by installation, registration and verified identity. The app remembers the save preference separately for each registration. Turning saving off leaves previous files untouched and starts a temporary session.

One window at a time can own the registration's store. A second connection falls back to temporary chats with a warning. Limits are 512 conversations, 10 MiB per file and 64 MiB total per registration. If a save fails, the client warns you and keeps the response in memory. Export the chat before closing it. The client does not evict older chats automatically.

![Reopening a saved local chat in a fresh session with synthetic data](screenshots/chat-plan-restored.png)

The screenshot below uses a synthetic provider on a private display. Live sign-in reached the account model picker. Inference and recovery tests used a local fixture.

![Two local turns using the synthetic Demo model on an 850 × 565 display](screenshots/chat-plan.png)

### Personal ChatGPT conversations

- **Website** opens a separate temporary browser. Sign in yourself and choose **Sync chats**. Sync and Open can expand a collapsed ChatGPT sidebar. If the site layout changes, open the sidebar yourself and sync again. Cached titles and imported history work without the browser.
- **Go offline** closes the temporary browser and keeps already loaded messages readable in memory. Sending and refreshing require a connection. Select × to clear these copies. They also clear on reconnect, account change or exit. [View offline chat](screenshots/chatgpt-offline.png).
- **Hide browser** appears after Sync on supported Chromium installations. It reopens the same temporary profile in the background. You can refresh, read and send from the native window. **Show browser** brings back the website. Finish any website draft, close extra tabs and wait for replies before hiding it.
- A browser process still runs while connected to the website. If the site requires a visible sign-in, the client tries to restore the window. Firefox stays visible. **Disconnect** or quitting the app closes the browser and removes the temporary profile on normal exit. The bridge never imports your usual browser profile.
- **Attach** or **Ctrl O** in website mode adds whole files. An **Upload** chip identifies each one. Add a message, then press **Send** to upload to the connected conversation. The client accepts up to ten nonempty files with distinct names and 20 MiB combined. ChatGPT may apply additional limits.
- Your Codex draft, local references and tools stay separate. If a selected file changes, review and reattach it. If the website reports an upload or submission problem, check the browser before retrying. It may have already received files. The app does not automatically retry.

![An upload attached to the ChatGPT composer using a synthetic site](screenshots/chatgpt-upload.png)

![ChatGPT in the native client with the temporary browser running in the background](screenshots/chatgpt-background.png)

### Separate history transport tests

The [Rust networking client](native-chat/README.md) is integrated with GTK. A [separate test build](tests/native_chat/README.md) signs in with a synthetic provider, loads paginated history, opens the selected branch and streams text into a tab. **Stop** ends local receipt and restores the draft. It cannot guarantee that the server stopped. The test uses no web renderer or JavaScript runtime.

This history protocol has no production registration. The plan sign-in above has its own separate transport. The following screenshot is from the isolated history test build.

![Synthetic reply streaming through the Rust transport into GTK](screenshots/native-chat-test.png)

The website bridge is experimental. The app server handles Codex threads directly. Website tests use an isolated local page and do not establish compatibility with every live ChatGPT account or layout.

## Files, media and Canvas

Press **Ctrl Shift J**, type **/artifacts** or choose **Chat files** from the ••• menu beside Recent. This view collects the local file cards and embedded images in the loaded Codex messages, newest first. Filter by sender, images or audio and video. Search by name, caption or path. Enter opens the first result. Use the copy icon for the full local path or **Save as** for a new copy. Existing files are protected from replacement.

![Chat files with a video, two images, an attachment and notes](screenshots/chat-files.png)

Check several files, then use **Save…** to choose a destination folder. **Select** checks all matching files across pages. Changing the filter keeps your selections, and the footer counts hidden ones. **Clear** unchecks everything. A duplicate name gets a number such as `mast (2).png`. The results show renamed copies and errors. Only failed files stay checked for retry.

![Saving three files with one selected item hidden by the search](screenshots/save-files.png)

The list is a snapshot. Reopen it after loading earlier messages or receiving another file. Local links point to the current file on disk. A moved or deleted file may be unavailable. Repeated paths appear once. The list retains up to 1,024 entries and 40 MiB of embedded image originals per chat. The saved image uses the original bytes even when the preview is smaller.

Open **Ctrl Shift E** or **/files** to browse the current folder without leaving the conversation. Filter the list, show hidden files, open a subfolder, preview a file, copy its path or attach it to the draft. The browser is read-only. It scans up to 10,000 entries per directory and skips symbolic links, special files and filenames it cannot safely display. Choose a project or send the first message in **No project** to give the chat a folder.

Check several files across folders, **Tree** and **Text** searches. Click the selected count to review paths or remove individual files. **Clear** resets the selection. **Attach** adds the group to your draft in selection order. Multiple hits in one file count once. If a selected file changes or the group exceeds the draft limits, the draft stays intact. Refresh and reselect any changed files before retrying.

![Reviewing files from several folders before attaching them](screenshots/pick-files.png)

Choose **Tree** to search nested file names or relative paths under the current folder. Select a result to preview it or use its paperclip to attach it. **Refresh** picks up new files. The index lives in memory and stores names and paths only. Hidden entries are optional. The search skips symbolic links, version-control folders, `node_modules`, `target`, `.venv` and `__pycache__`. Browse into an excluded folder directly to search it.

The panel reports skipped entries and partial searches. Each scan covers up to 50,000 entries, 32 levels and 16 MiB of indexed paths, with up to 1,000 matches displayed.

![Searching for owl files across subfolders](screenshots/file-tree.png)

In **Tree** or **Text**, choose **Filter** to narrow the results by file or folder. For example, `*.md, *.txt, !archive/**` searches Markdown and text files outside the archive folder. Use `?` for one character, `*` within a name, `**` across folders and `./` for the current folder. Exclusions beginning with `!` take priority. Patterns ignore case and accept up to 16 comma-separated entries within 256 characters. Toggle **Filter** off to clear them.

![Searching for owl in Markdown and text files outside the archive](screenshots/file-patterns.png)

Choose **Text** and enter a phrase to search inside files under the current folder. Results show the relative path, line number and a highlighted excerpt. Click one to preview the matching line or press Enter to open the first result. The paperclip attaches the entire file. If it changed after the search, refresh the results first.

![Searching workspace files for a phrase beside a conversation](screenshots/contents.png)

Text search ignores case and treats the query literally. It uses the Tree exclusions and skips binary files, invalid UTF-8 and files larger than 512 KiB. Each search accepts up to 256 characters and returns one result per matching line, up to 1,000 lines. Scans stop at 10,000 candidates, 64 MiB or ten seconds of content scanning.

Codex can display generated images, local image links, audio and video in the conversation. Play media with the inline controls or click **Preview** on an audio or video card for a separate player. Remote media links do not trigger background downloads. A document link or **Ctrl P** opens a side preview. The preview can take the full width on small screens.

**ODT, OTT and DOCX** previews show headings, emphasis, lists and simple tables in a layout that fits the window. Page breaks, fonts and spacing can differ from the original. **Ctrl M** switches to extracted text. **Ctrl F** searches the current view. Copy and **Edit copy** use the plain text. Large or complex documents fall back to text when available.

![An ODT field guide with headings, a list and a table at 850 × 565](screenshots/office-doc.png)

Click a generated image, an embedded attachment or an image in **Chat files** to open Preview. Drag to pan. With Preview focused, use **+** and **−** to zoom, **0** for Fit, **W** for Width, **1** for 1:1 and **R** to rotate. Rotation affects only the preview. PNG, JPEG, GIF and WebP previews use the first frame and a maximum edge of 2,560 pixels. The 1:1 view uses preview pixels. Hover over the size for original dimensions when scaled down. With no region selected, **Ctrl C** copies the upright first frame at preview resolution, independent of zoom and rotation. **Ctrl S** or **Save as** saves the original bytes, including any animation, to a new file. If you edit a source image while it is open, reopen it to save a fresh copy.

To copy part of the image, click **Region** or press **S**, drag across the image and press **Ctrl C**. The copy uses the visible orientation and the preview’s underlying pixels, even when zoomed. Arrow keys move the selection by one pixel. Hold **Shift** with the arrows to resize it. **Esc** returns to panning and full-image copying. **Save as** always saves the whole original.

![Selecting a rectangular image region on an 850 by 565 display](screenshots/image-region.png)

![Copy and Save as on an 850 by 565 image preview](screenshots/image-actions.png)

![A generated poster open beside the chat with zoom and rotation controls](screenshots/image-preview.png)

Choose **Play GIF** on an animated image in the conversation. Pause, resume, loop or stop it without opening a separate player. Playback starts on demand and only one GIF plays at a time. Preview shows the first frame. Inline animation supports up to 512 frames and 32 million pixels across all full frames within the 20 MiB image limit. Larger animations can show a still image. Saving a GIF keeps the original animation.

![An animated orbit with playback controls in a compact chat](screenshots/gif-playback.png)

Open a UTF-8 CSV or TSV file to see a read-only table. Choose a cell, move with the arrow keys and press **Ctrl C** to copy its full value. Hold **Shift** and click or use the arrow keys to select a range. Click a row number to select that row or press **Ctrl A** for the whole table. Copying a range puts tab-separated values on the clipboard. **Ctrl F** searches the cells. **Ctrl M** switches between the table and source. Formula text stays literal. A workspace search result opens at the matching source line.

![Selecting a range in a local CSV in the side preview](screenshots/table-preview.png)

The table supports up to 32 columns, 20,000 rows, 100,000 cells and 8 KiB per cell. Files within the text preview limit that exceed a table limit or have invalid quoting open as source.

For XLSX and ODS workbooks, use the sheet selector or arrows above the grid. **Ctrl F** searches the selected sheet. **Ctrl M** shows its tab-separated text. **Edit copy** opens a separate TSV document in Canvas. The workbook stays unchanged.

![A selected range and worksheet controls beside the Codex transcript](screenshots/workbook.png)

Workbook preview reads cell values locally using `unzip`. It shows cached formula results or literal formula text without recalculation. Charts, styling and spreadsheet number formats are omitted. Limits include 16 sheets, 512 KiB of decoded text per sheet, 8 MiB per XML part and 24 MiB of XML in total, plus the table limits above.

Press **Ctrl F** in a PDF or use the magnifier beside the page number. **Enter** or **F3** goes to the next text match, including on later pages. Hold **Shift** to go back. **Aa** toggles case matching and **Esc** closes search. Highlights cover the matching words, including when you zoom or rotate.

![A matching phrase on the second PDF page beside the transcript](screenshots/pdf-search.png)

Search uses the PDF’s existing text layer and Poppler’s `pdftotext -tsv`. Scans without text need OCR first. Limits are 1 MiB of extracted text, 160,000 words and 12 MiB of intermediate data.

With the PDF pane focused, use **Page Up** and **Page Down**, **Home** and **End**, or **Ctrl L** to enter a page number. Press **+** or **−** to zoom, **0** to fit the page, **W** to fit the width or **R** to rotate clockwise. Drag to pan. Zoom and rotation carry over to the next page. Pages first appear at up to 1,440 pixels on the long edge. When zoom or display scaling calls for finer detail, the app renders a sharper copy in the background, up to 3,600 pixels and about nine megapixels. Your pan position and search highlights stay in place.

![Fine print and line pairs on a magnified PDF test page](screenshots/pdf-detail.png)

Click the language or line count above a code block to fold or expand it. **Wrap** fits long lines to the chat width. **Ctrl F** temporarily opens a folded match. Closing Find restores the fold unless you changed it yourself. **Copy** and **Canvas** use the original source even if the block is wrapped or folded.

![A wrapped command and a folded code sample on a laptop](screenshots/code-wrap.png)

Open a code block in **Canvas** or press **Ctrl Shift C** to return to the last document or start a blank one. Edit text with syntax highlighting, undo, redo and Save As. This editor does not run code or synchronize to hosted ChatGPT Canvas.

Click the line and column indicator in Canvas or press **Ctrl G** to jump to a line or an exact position such as `3:5`. Counting starts at one. Use **Ctrl ]** and **Ctrl [** to indent and outdent lines. Tab and Shift Tab also work with a selection. **Ctrl /** toggles line comments for supported source files. Each operation is a single undo step.

![Canvas line navigation and editing commands](screenshots/canvas-lines.png)

Use the document count to open the switcher, add a blank canvas or close one document. With the panel focused, use **Ctrl Page Up** and **Ctrl Page Down** to cycle or **Ctrl W** to close the selected canvas. Each document keeps its own cursor, selection and undo history. Hiding Preview with the top × retains your work. An orange dot indicates unsaved edits. Use **Save As** to keep a local copy before quitting.

![Switching among three edited Canvas documents on a laptop](screenshots/canvases.png)

Select **Preview Markdown** or press **Ctrl M** to see headings, emphasis, checklists, code and tables. Choose **Source** to keep editing. Read-only Markdown files also support the toggle. Search and Replace return you to the source. Saving from preview writes the original Markdown. Links ask before opening, and the renderer never downloads images.

![Canvas showing a Markdown table, checklist and Rust code on a laptop](screenshots/markdown.png)

Preview accepts up to 64 KiB, 128 blocks and 1,024 pipe characters per document. Larger documents stay editable as source.

In an edited Canvas, choose **Changes** or press **Ctrl D** to compare your draft with the text you opened or last saved. **Ctrl F** searches the patch, **Alt ↑** and **Alt ↓** move between changes and **Copy diff** copies the comparison. **Esc** returns to the editor with the selection and undo history intact.

![Reviewing two changed sections of a Canvas](screenshots/canvas-changes.png)

Comparisons run locally in memory. Each version can have up to 100,000 lines. The patch can contain up to 50,000 lines or 2 MiB. The comparison may group repetitive lines.

A window can hold up to eight canvases. New documents can have up to 1,048,576 characters. Opening one also checks that the combined contents fit within 4,194,304 characters.

Press **Ctrl F** with focus in a text preview or Canvas, or select its search icon. Search is case-insensitive and independent of the conversation search. Enter or F3 moves forward, Shift Enter or Shift F3 moves back and Esc closes Find. This works with extracted office text too. Queries are limited to 512 characters. Canvas search supports up to 1,048,576 characters.

![Independent search in the chat and Canvas](screenshots/preview-find.png)

In an editable Canvas, select text and press **Ctrl H** to find and replace it. Toggle **Aa** to match case. Enter in the replacement field changes one match. **Replace all** is a single undo step. An empty replacement removes the matches. Changes stay in Canvas until you save a copy. File previews remain read-only.

![Find and Replace in Canvas on an 850 × 565 display](screenshots/replace.png)

Replies support headings, checklists, bullet points, block quotes, inline code and emphasis. HTTP and HTTPS links show the hostname and complete address before you choose **Copy link** or **Open browser**. Opening uses the default desktop browser. Local source references such as `[parser](src/parser.rs#L42)` and `[parser](src/parser.rs:42:3)` open the referenced line in Preview.

Markdown tables have selectable text, column alignment and local file links that open in Preview. Wide tables scroll sideways inside the reply. **Ctrl F** brings a matching cell into view. Tables over 24 columns or 640 cells fall back to text.

![A native Markdown table with aligned columns and an orange unread chat in the sidebar](screenshots/tables.png)

| PDF preview | Editable Canvas |
| --- | --- |
| ![Page two of a six-page PDF with zoom and rotate controls](screenshots/preview.png) | ![Rust in Canvas](screenshots/canvas.png) |

![Generated artwork displayed inside a message](screenshots/image.png)

## Approvals without a blocked chat

Press **F7** or use **/approvals** in a Codex conversation to see all its waiting and deferred requests together. Select a row to inspect it. You can decide on requests in any order. Opening this window keeps the 30-second timer running. If a request expires while you read, select it under **Deferred** to request a retry.

![A command and a separate permission request awaiting review](screenshots/approval-list.png)

**Auto review** in the filter shows the server’s decision, risk assessment, review time and explanation when supplied. A denial can trigger a permission notification. Past decisions are read-only. Check the conversation to see whether an allowed action succeeded.

![A network request denied by Auto review, with the reason and risk level](screenshots/auto-review.png)

This window keeps up to 100 recent decisions across chats in memory. It shows only the current chat’s entries. The log clears on disconnect, account change or exit. It omits raw commands, browser form values and patches. Server explanations can still contain sensitive details.

**Auto review** is selected by default. Codex reviews supported tool requests using `approvalsReviewer=auto_review` and `approvalPolicy=on-request`. Choose **Ask me** for manual decisions. The independent sandbox control starts in **Read only**. Choose **Workspace write** if Codex needs to edit your project. To change it later, wait for the task to finish and open Chat Settings. On an attached chat, the client checks the server’s response against the selected access, folder and reviewer before re-enabling Send. If verification fails or times out, the client keeps the draft, selects **Read only** and requires a fresh session check on the next send.

![An existing chat set to workspace write with an unsent draft](screenshots/chat-access.png)

When a command, network access, change, permission or browser action needs your decision, an inline review shows what was requested. You can type while it counts down.

- **Allow once** accepts that action. A permission request marked **Allow for turn** is scoped to the current turn. **Decline** closes the request.
- **Later**, or 30 seconds with no answer, returns a negative decision, keeps the request in the chat and asks Codex to continue independent work. If the task depends entirely on that action, Codex may finish the turn.
- **Review → Approve retry** sends a steering message to the active turn. If that turn has ended, it starts a follow-up in the same chat and preserves your draft and attachments. A matching request can use the decision once. Different commands, scopes, targets or patches require their own review. Managed human checkpoints and terminal input can require a fresh decision.
- Deferred requests stay with their chat when you switch tasks. **Dismiss** drops one. **Stop** clears that chat’s reviews, and quitting clears all reviews. Approval does not guarantee that the model will retry or that the backend will allow the action.

## Attachments

Press **Alt O** or click the attachment count to manage a draft. Use ↑ and ↓ to select, **Alt ↑** and **Alt ↓** to reorder, **Enter** to inspect and **Delete** to remove an item from the draft. Reordering and removing restored paths do not read or delete the original files. Press **Esc** to return to the composer.

![Reviewing a draft and moving files before sending](screenshots/attachment-manager.png)

Type `@` followed by part of a filename to search the current project. Choose with ↑ or ↓ and Tab or Enter, or click a result. The composer inserts an editable path. An unchanged selection in the same project sends a structured file reference. To include the file contents, use an attachment instead.

Type `$` or use `/skills` to see enabled skills from the Codex server. Selecting a skill adds a removable chip. The server loads its instructions when you send, steer or run the queued message. Project-specific skills require a chat folder.

![Skill suggestions above a draft with a file mention](screenshots/skills.png)

Drop local files onto the composer, use the picker or paste. Click an attachment's name to inspect what will be sent. Click **×** to remove it. If a local file changes, choose **Reload** and review the new contents or path before clicking **Use update**. Attachments are sent with your message. You can select up to 16 files with 40 MiB of inline data in total.

![Inspecting a pasted image before sending the draft](screenshots/inspect.png)

PDF, ODT and DOCX attachments start as **PATH**. Click the chip, choose **Extract text** and review the local result. **Use text** adds the filename and text to your draft. To reverse it, open the chip and select **Path only**. Reviewed text excludes page layout and images. Choosing text does not grant browser upload access to the original document.

For a PDF, leave **Pages** blank to extract the whole document or type a selection like `2-4, 7`. Page numbers start at 1. Enter up to eight non-overlapping groups in ascending order. **Edit pages** lets you revise the selection before accepting it. Codex receives the filename, selected page numbers and reviewed text.

![Reviewing extracted PDF pages before choosing Use text](screenshots/pdf-pages.png)

Extraction uses `pdftotext` for PDF, `pdfinfo` to validate selected pages and `unzip` for Office documents. It accepts files up to 128 MiB, office XML up to 8 MiB and extracted UTF-8 text up to 64 KiB. Scans need a text layer. If the file changes, review the new version before sending.

| Chip | What Codex receives |
| --- | --- |
| IMG | An image input for PNG, JPEG, GIF, WebP or a pasted picture, up to 20 MiB each |
| TEXT | UTF-8 data up to 64 KiB, included in the message |
| PATH | The local path of another file. Reading it depends on backend permissions |
| SKILL | The selected skill name and path for Codex to load |

Sending a local file reference to Codex is separate from uploading its contents to a website.

## Browser

Turn on the **globe** next to the paperclip before the first send. This registers the `native_browser` tool. A separate, visible browser starts on first use with a temporary profile. The globe can be enabled again for a known browser chat or one with a browser call in the loaded history. Sign-ins from your usual browser are separate. Turning the globe off closes the temporary browser. Background tasks keep their browsers while they work. Leaving an idle chat closes its temporary browser.

The tool returns excerpts of visible page text and numbered controls to Codex. It supports opening public HTTPS pages, reading, scrolling, going back, clicking, filling fields, uploading attached files, downloading supported files and closing the window. It does not expose a general script executor. Some sites need pop-ups, hidden upload controls, WebSockets or other features this limited browser does not support.

**Auto review** uses local rules for browser actions. Routine navigation, searches, clicks and supported downloads can proceed unattended. For an unattended upload, attach the file to the current message and explicitly request an upload to the exact destination hostname. If attaching several files, include the desired filename. Cross-site transfers, ambiguous destinations and consequential actions can bring up the review strip. **Ask me** reviews navigation, clicks, fills and transfers individually.

Uploads and downloads support common audio, video, image, PDF and text formats up to 40 MiB per file. Downloads go to the desktop Downloads folder under `Codex Native`. Existing names are preserved by adding a number. The client never launches downloaded files. The size check limits what is saved, though the browser may buffer data first.

Only enable the tool for sites you trust. The browser checks labels and form types for sensitive actions. A website can still behave unexpectedly or transmit data immediately when a file is selected. Handle sign-in, personal details, checkout and payment yourself. For example, Codex can help compare listings on Allegro and leave the site open for you. This release has not been tested with a live shopping account.

## Phone access

### Android companion

[Download the Android APK](https://github.com/aridlin/codex-native/releases/download/v0.53.0/codex-native-android.apk) · [APK checksum](https://github.com/aridlin/codex-native/releases/download/v0.53.0/codex-native-android.apk.sha256) · [Relay setup and Android build](companion/README.md)

The independent companion requires Android 10 or newer and a Linux computer configured for the private relay. The public download does not contain a relay host key. Open Codex Native on Linux, sign in through Codex, then choose **Remote → Android / Codex Native → Pair phone**. Scan the QR using a camera that supports app links or paste the invitation into the companion. Tap **Connect laptop**. Confirm **Match & pair** on Linux only if the six digits match. The invitation expires after five minutes. Treat the link and QR as private.

The pairing survives restarts on both devices. Keep the desktop app running. **Pause** persists across restarts without unpairing. **Resume** reconnects. **Forget** on Linux revokes access and disconnects the active phone. **Link → Forget laptop** on Android removes its local key. One phone pairs with one Codex account and workspace at a time.

Choose **Model** in an idle chat to set the composer and new-chat defaults on the laptop. During a task, choose **Model** to change the model or reasoning level for that turn. Available choices come from the connected Codex backend.

With both apps on v0.47.0 or later, the phone waits for Codex to confirm a send or steer. Queue confirms that the laptop added the item to its queue. You can keep typing while you wait. If delivery is uncertain, check the chat before retrying. You can edit the text and retry after confirmation if the original laptop draft and attachment are unchanged. The phone never resends automatically.

The companion covers recent Codex conversations, new tasks, live replies, Plan, Steer, Queue, Stop, regular questions and approval decisions. The phone shows up to 80 recent message rows with a size cap. It can attach one file per message or save an available project file or image from the chat, up to 6 MiB each. Uploads stay in the laptop’s private `codex-native/phone-files` data folder so saved conversations can still reference them. Use the desktop for confidential fields, detailed tools, full history, larger files and ChatGPT plan conversations.

#### Set chat limits from Android

With v0.53.0 or later on both devices, the chat list shows the remaining account allowance for the laptop’s preferred window. Tap the percentage to see all reported windows. Open a chat and tap its percentage beside **Queue** to set either or both limits.

- Select a window. Drag the orange stopper to the percentage you want to keep. With 67% left, setting 57% leaves ten percentage points before this chat stops. **−1** and **+1** fine-tune the position. **Clear** removes the stopper.
- Set an optional token cap for this chat. Changing an existing cap keeps the count. Clearing the field and applying resets the count.
- Choose **Apply limits** and confirm. The laptop uses the stop behavior selected in **Settings → Chat budgets**. Reaching either limit blocks further turns. Lower the stopper, increase the cap or clear the relevant limit to continue.

All chats share the account allowance. Another task can move the meter, and readings can arrive after a limit has been crossed. A missing reading keeps a saved stopper in force. If the task or usage changes while editing, tap **Reload** and review the current values before applying.

| Weekly budget | Stopper reached |
| --- | --- |
| ![Android budget with ten percentage points available](screenshots/android-budget.png) | ![Android chat paused at the five-hour stopper](screenshots/android-stopper.png) |

#### Manage the laptop queue from Android

With v0.52.0 or later on both devices, open an existing Codex chat and tap **Queue ›** beside the status. The phone shows the same follow-ups as Linux, six at a time. **Add** puts plain text in a paused queue. **Edit** keeps existing attachments. Move a message earlier or later, or remove it. Use the regular composer to queue a new attachment during a task.

When idle, choose **Run only this** to send one message or **Start all** to process the list in order. During a task, **Pause queue** holds future messages without stopping the current task. **Resume** lets the queue continue after a successful turn. **Steer now** offers a queued message to the running task.

If the queue or task changes on the laptop, tap **Reload** and check the new order. Close the laptop queue editor before making changes from the phone. For messages over 64 KiB the phone shows an excerpt. Use the desktop to edit or send those messages individually.

| Paused follow-ups | Running task |
| --- | --- |
| ![Edit and reorder queued messages on Android](screenshots/android-queue.png) | ![Pause or steer a queued message during a task](screenshots/android-steer.png) |

#### Preview files on Android

In a Codex reply, tap an underlined filename or **Preview** on a file card. Use **Save** to choose a destination. Previewing a file leaves it out of Downloads. The 6 MiB transfer limit applies to previews and downloads.

- Swipe code sideways or tap **Wrap** to fit the screen. **Copy** copies just the code.
- View images and step through PDF pages with **Prev** and **Next**. Tap **2×** to zoom, then drag to pan. Animated images show a still frame.
- The latest four available embedded Codex images can show small previews automatically. Files on the laptop load on request.
- Play audio or video with the phone’s built-in codecs. Playback starts on **Play** and pauses when the app leaves the foreground.
- Read UTF-8 text, Markdown and source files up to the first 128 KiB. HTML and SVG open as source. Use **Save** for other formats.

| Code and generated images | PDF preview |
| --- | --- |
| ![Synthetic reply with code and a lamp illustration on Android](screenshots/android-reply.png) | ![A two-page PDF open on the Android emulator](screenshots/android-pdf.png) |

#### Phone drafts and search

Leave a chat with the back arrow to keep your draft. **Drafts / On this phone** lists unsent messages, including new chats with no conversation ID yet. Search matches recent chat names, draft text and attachment names. Use **×** beside a draft to delete it after confirmation.

The phone autosaves after a short typing pause and when leaving a chat. It keeps an encrypted local copy of the selected attachment, up to 6 MiB, and uses the Android Keystore to protect drafts. Opening a draft requires the paired laptop. A restored draft stays in the composer until you choose to send it. If the last delivery is uncertain, check the chat before retrying. Forgetting the laptop on Android removes phone drafts and the local pairing key.

![Phone drafts and recent conversations on an emulator](screenshots/android-drafts.png)

#### Background alerts on Android

On a paired phone, open **Link → Enable alerts** and allow notifications. This is optional. Android shows a persistent connection notification. **Stop alerts** there or **Link → Turn off alerts** disconnects background listening and keeps the pairing. Without this option, opening the app reconnects it.

Questions, permissions and task results use separate Android notification channels. The laptop’s category switches, snooze and per-chat mutes apply. The phone skips alerts for the chat you’re viewing on the phone. Tap an alert to open its chat. If you have an unsent draft elsewhere, a link appears above the chat so you can finish it first. Notifications contain generic titles. They omit message text, commands and filenames.

Keep the laptop awake and Codex Native running. While the app is in the background, the phone checks for new alert metadata every few seconds over the paired connection. This uses battery and data. Android power management or lost connectivity can delay delivery. After a short interruption the phone can catch up on up to 64 alerts from the last five minutes of the same desktop session. Relaunch the app after a force stop or reboot. Both apps need v0.48.0 or newer for alerts.

![Android laptop link and background alert controls](screenshots/android-alerts.png)

#### Companion screens

| Chats on the paired computer | Live task and queued follow-up | Model and reasoning |
| --- | --- | --- |
| ![Android recent chats on an emulator](screenshots/android-home.png) | ![Android task with an attached file and a question](screenshots/android-work.png) | ![Reasoning choices from a test backend](screenshots/android-model.png) |

### ChatGPT Remote

Turn on **Remote** and select **Pair phone**. Scan the QR code privately with your own phone while signed into the same ChatGPT account and workspace. Complete verification on the phone. Keep Codex Native open and the computer awake. A paired device may have access to local chats, files and tools. Keep pairing codes private.

When the backend supplies a separate manual code, **Show code** switches to it. Use **Show QR** to switch back. If QR rendering is unavailable, the panel uses the manual code when possible. Closing the panel clears the local codes and stops checking their status. The server controls expiry.

Remote starts off. The switch is remembered separately for each account and workspace when the server supplies both identifiers. Otherwise the panel shows that the choice lasts for the session. The client asks the installed server to host while the window is open. It does not install a listener or a background daemon. Turn the switch off to stop future launches from enabling Remote.

A Remote request with no reply for 12 seconds releases the controls. Refresh to check the status. [**Retry**](screenshots/remote-retry.png) starts a stopped host or restarts a failed connection created by this client. It keeps your saved preference. If a stop fails, access may still be on. Try turning it off again or close Codex Native.

Once connected, open [**Remote → Devices**](screenshots/devices.png) to view paired devices and when they were last seen. Use the short identifier to distinguish devices with the same name. Select **Revoke** and confirm the device to remove its access. This requires a server that provides the environment ID and device management.

**Another server already online (HTTP 409)** means another Codex host is using this connection. Turn off Remote there or close that host. The server retries automatically. Linux hosting is experimental. Availability depends on your backend, account and workspace. Sign-in, QR and manual pairing, device management, timeouts and conflict handling were tested with synthetic accounts. Live phone pairing remains unverified. [The official mobile guide](https://learn.chatgpt.com/docs/remote-connections) lists macOS and Windows hosts.

## Implementation and verification

The screenshots use synthetic conversations and local sample files on an offscreen display. The app icon is an original Dither Press terminal bubble. The installed launcher uses an SVG and portable windows embed multiple raster sizes.

An isolated restart test compared the same transcript region pixel by pixel at 850 × 565 with a new result pending. PDF checks compared extracted text with sample Codex and ChatGPT messages, including Polish text, and tested cancellation during an account change. A synthetic PDF with 76 line pairs measured zoom detail at 250% and a separate check used a 2× display.

Tests with the installed server and a local model checked the next model call after a live switch, restoration of the original settings on the next turn, rejection of incompatible changes and manual read state updates.

A local model spawned a child agent on the installed server. An isolated notification service received one completion alert for the parent and none for the child. The agent view showed the child’s saved reply and reopened from the parent history without resuming the child. A separate disposable Codex profile checked memory settings, summary display and delayed replies. Git checks used a temporary repository with staged and unstaged edits and unusual filenames. Tests compared copied patches and the unchanged Git index. Web result and tool progress checks used synthetic events.

The client prefers the installed desktop backend at `/usr/lib/chatgpt/resources/codex`, then `codex` on PATH. Set `CODEX_NATIVE_BIN` to an absolute executable path to override it. The desktop reference was package 26.1218.51550 with Codex 0.180.0-alpha.5.1. The native client identifies itself as `codex_native`. It uses the [Codex app server](https://developers.openai.com/codex/app-server/) via standard input and output, including thread listing, loading, resuming, streaming, steering and interruption. The server loads normal project instructions and configuration. On each Codex turn, the Rust client sends separate application context for opening local files and displaying media. In **No project**, it also asks the model to use `work/` for scratch files and `outputs/` for finished work. The server keeps its model instructions, configured developer instructions and project rules. See the [context builder](src/server.rs). This covers the features implemented here. Other desktop integrations can supply different context.

A regular launch requests thread metadata from your Codex profile. Live messages can consume usage, change conversation history and invoke your configured tools. Concurrent Codex tasks share your account allowance and can edit the same files if you give them overlapping projects. Use separate folders for independent edits. Avoid editing the same thread from multiple clients simultaneously. Wait for a ChatGPT browser send to finish before switching conversations. Desktop-specific injected instructions and live voice conversations are outside this build. Dictation uses a separate offline transcription tool.

The executable needs GTK 4.12 or later and compatible Linux system libraries. Archivo Black and IBM Plex Mono provide the intended typography. Phone QR rendering uses `/usr/bin/qrencode`. The optional browser uses Node, the installed ChatGPT package's Playwright Core at `/usr/lib/chatgpt/resources/cua_node/lib/node_modules/playwright-core`, and an installed Playwright Chromium or Firefox, or a supported system Chromium. The helper scripts are embedded in the binary.

Optional Linux tools include `sqlite3` for desktop titles, `unzip` for ZIP and office text, Poppler’s `pdfinfo`, `pdftocairo` and `pdftotext` for PDFs, ImageMagick, `prlimit` and `timeout` for previews, and a working GTK media backend with suitable GStreamer codecs for playback. Compile from source if your distribution has older runtime libraries. Use Rust 1.90 or later with Cargo, pkg-config, a C toolchain and GTK 4 development headers.

Recovery's mast, fold, track and rule artwork is compiled from `art/`. Dither Press contours, registration marks and six screen patterns at nine densities are drawn in Rust. Live text updates are batched by frame. The progress meter only listens to the frame clock while busy.

```sh
cargo build --locked --release
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
./install.sh target/release/codex-native
```

### Verification

An isolated ChatGPT fixture checked sidebar opening, a switch from one visible Chromium window to zero and back, a single send while hidden, login fallback and temporary profile removal. The Codex server and a loopback model handled three turns in one thread while access changed from read-only to workspace write and back. A synthetic recorder and whisper.cpp tested editing a transcript and inserting it into a draft without sending. These tests used no live ChatGPT account or physical microphone.

An isolated restart with the installed Codex app server, a local model and synthetic account metadata verified bookmark lookup by thread, turn and item. Tests also checked an unread result while viewing an older reply, separate workspaces, notification pauses and expiry, changes before and after a Canvas save, and Git history with root, merge and shallow commits.

An isolated Codex app-server with a local model tested steering a background turn, queuing a follow-up and handling unconfirmed delivery. Additional checks covered a turn ending mid-edit, selection during a burst of alerts, multi-file attachment order, changed files and page excerpts from a 55-page PDF. The attachment tests compared the submitted text to the local extraction.

An isolated laptop session tested saved prompts from draft text, editing, search, a delete confirmation, repeated fields, undo, account isolation and a relaunch. The mock server checked the exact text sent after insertion. Image checks compared clipboard pixels and saved bytes for embedded and large local images. Canvas tests exercised Unicode navigation, indentation, commenting, undo and keyboard focus. Git tests used disposable repositories and verified the index and working files separately before and after each hunk selection.

Offscreen checks covered dynamic sidebar filters, the timer and plan during a question, activity changes without a new turn and preservation of the live draft. ChatGPT checks compared the clipboard and Markdown file for a 70-message import. LibreOffice-generated XLSX and ODS workbooks exercised the sheet selector, cached values, range copying and TSV editing.

The multiline draft test adds a line with a file mention and a skill attached, closes the editor with Esc and checks the exact inputs received on Send. A separate 850 × 565 test verified undo, a pending question, and the orange unread marker until returning to the transcript. A synthetic ChatGPT import checked local search, excerpts, older results and isolation from the Codex backend.

The document checks compared PDF, ODT and DOCX text and UTF-8 byte ranges with the submitted input. A modified PDF paused the queued item and preserved a separate draft. The table checks covered quoted multiline cells, original line endings and searching a 1,729-row file.

The formatted document checks covered headings, emphasis, lists, tables, Find, plain text fallback and Edit copy. Saving a group of seven files exercised two missing sources, existing names and a symbolic link. Retrying just the two missing files after restoring them preserved the earlier copies.

Separate offscreen tests checked decisions made out of order, a real 30-second timeout, an expired button, a changed command and a single matching retry. Auto review notifications were simulated using the installed server’s schema. The document tests checked quotes from Rust, Markdown, ODT, CSV and the second worksheet of an ODS workbook. GIF checks compared saved bytes with local and embedded originals. A temporary Git repository exercised patch navigation and search beyond the first 2,500 lines without changing the index.

On the installed Codex app server, six temporary conversations went through revisioned unread and read changes. Two were also archived and restored by ID. No model turn started. A separate synthetic server changed chats during review to verify that only the unchanged idle chat moved. The question checks included multiline replies, masked answers, keyboard navigation and editing from the review list.

Offscreen tests verified quoting selected text, table cells and code into an existing draft, undo, per-chat muting across restarts, retained orange results and restoring desktop alerts. Workspace text search checks included stale files, nested folders, matching line previews and whole-file attachments. Canvas checks covered selection, undo, switching documents and saving the original Markdown from preview.

Tab tests used Xvfb at 850 × 565. They covered 13 tabs, searching by draft and status, restoring closed drafts in place, drag reordering, detaching, docking, a canceled drag, live tasks, steering, a question and an approval in a separate window. Wayland drag behavior still needs a live check. A local test service verified that the offline action closes the connection, preserves loaded text and blocks sends. A separate local provider verified desktop guidance and unchanged user messages through the installed Codex app server.

The screenshots were captured from GTK on private offscreen Xvfb displays with synthetic chats, example documents and sample usage data. Tests cover the Dither Press masks, message parsing, attachments, chat budgets, automatic update validation and other client behavior. The GUI checks include a right-edge drag, all three stop modes, choice submission, text entry and file previews. The bundled Codex app server was also exercised with a temporary profile and a local model fixture for Plan and Default questions, token updates, attachments, project instructions, browser calls and delayed approvals.

Offscreen tests exercised Activity with banners both on and off, opening a pending question, filtering results, clearing the list and changing accounts. Restart checks covered a hidden ChatGPT draft, a detached Codex draft, workspace separation, text recovery, an autosave failure, explicit sending and turning off autosave. Other tests used a draft during an active turn to check action search and a nested folder to verify which file reached the test backend.

The [integration tests](tests/README.md) run against isolated GTK windows and synthetic backends. They check concurrent tasks, background budget stops, queue handling, question routing, draft restoration, status, branching, file mentions, skills, disconnects, unread revisions and account changes. Separate checks used the installed Codex app server and a local model for interrupted sessions, grouped questions, steering queued messages and attachments, restoring a paused queue after restart, running a single follow-up, concurrent turns, branching, plan handoff, command execution, two-file edits, message search, skill loading and MCP form responses. The progress checklist was exercised with synthetic events. A private notification service exercised filtered history, late clicks, approval requests, disconnects and unread receipts.

Goal checks with the installed backend and a local model covered automatic turns, reopening without starting work, pausing, resuming, clearing and both goal and local chat limits. The keyboard test also simulates a second automatic turn starting while the client requests a pause. Separate offscreen checks covered prompt recall across chats, table search and file previews.

The keyboard regression for diff comments opens a saved chat, selects two added lines, checks the exact autosaved draft and undoes the insertion. A separate Git test checked a mixed addition and removal, canceling, and byte comparisons of the worktree file and Git index. A nested Wayland test at 125% scaling reproduced a stale model dropdown swallowing the next click on Access after a layout change. The same test passed with the fix.

Code review checks used the installed backend, a temporary Git repository and a local model. They covered all four targets, a running review interrupted by its child turn ID, a queued follow-up in the background, and reopening the conversation. The synthetic keyboard test covers the custom picker and Stop. Offscreen checks also covered Markdown links, jumping to the cited line and independent search in the transcript, ODT preview and Canvas.

Tests with the installed server covered branching before and after a turn, restoring an unsent first-turn edit, listing temporary MCP servers, inserting a tool name into a draft and stopping individual background commands. The server accepted and replayed structured app mentions. The populated Apps screenshot uses synthetic data. Live connector activation, a personal ChatGPT session, phone pairing, real purchases and performance benchmarks were outside these tests.

The installed server stored and reordered synthetic chats in sections, returned filtered search results and kept the chats when a section was deleted. An export check saved 12 turns from two history pages. Another compared copied Markdown with a private file and checked that a sample command appeared only after opting in. A fixture plugin supplied a skill to the local model on Send. Canvas checks covered selection, case matching, replacement, undo and redo at 1120 × 700 and 850 × 565.

An isolated notification service checked questions, approval requests and completed tasks with a full-width Canvas. Alerts opened the correct chat without answering a question or granting permission. Returning to the latest message cleared the orange row and sent a single read receipt. File checks covered original image bytes, private copies, attachment changes, video playback and a six-page PDF.

A disposable profile on the installed Codex server verified interactive shell input, output, resize, interrupt, stop, disconnect and workspace writes. Skills checks used a local model and isolated configuration. Text size checks covered wrapped drafts, restored preferences, scrolling within a long conversation and independent PDF controls.

The Tasks check opened a question in another chat, let a simulated approval expire and verified that an old Stop confirmation could not interrupt the next turn. A separate local model check covered queue edits with attachments, pause and resume, cross-page reordering and rejected steering. Laptop tests checked duplicate prompts, older messages, generated images, pan, zoom and rotation.

The usage checks used synthetic reports, including stale replies, mismatched thread IDs and a timed outage. Two temporary MCP servers exercised catalog paging, explicit reads, binary handling and clipboard text. Disposable Git repositories covered staging and unstaging, renames, partially staged edits and changes made while confirmation was open. Canvas checks included document switching, cursor and undo history, opening limits, private Save As and close confirmation.

This is an independent project. OpenAI does not publish or support this client.
