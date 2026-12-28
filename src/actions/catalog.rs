//! Explicit allowlist of destinations. The composer's slash parser can
//! replace or send the user's text. Do not use it to activate these rows.
use crate::{
    Event, agents, board, chat_memory, code_review, flow, goal, model_picker, remote, sections,
    stats, tabs, terminals, tools,
};

pub(super) enum Target {
    Open(fn() -> Event),
    Codex(fn() -> Event),
    Search,
    Settings,
    Help,
    Hint,
}

pub(super) struct Item {
    pub title: &'static str,
    pub slash: &'static str,
    pub keys: &'static str,
    terms: &'static str,
    pub target: Target,
}
const fn entry(
    title: &'static str,
    slash: &'static str,
    keys: &'static str,
    terms: &'static str,
    target: Target,
) -> Item {
    Item {
        title,
        slash,
        keys,
        terms,
        target,
    }
}
const fn key(title: &'static str, keys: &'static str, terms: &'static str) -> Item {
    entry(title, "", keys, terms, Target::Hint)
}

use Target::{Codex, Open};

#[rustfmt::skip]
const ITEMS: &[Item] = &[
    entry("Tasks needing attention", "/tasks", "Ctrl Shift K", "running waiting approvals permission unread done", Open(||Event::Board(board::Action::Open))),
    entry("Notification history", "/activity", "Ctrl Shift X", "alerts questions permissions completed tasks", Open(||Event::Activity)),
    entry("Approvals in this chat", "/approvals", "F7", "permissions commands deferred auto review decisions", Codex(||Event::Approvals)),
    entry("Turn progress", "/progress", "F4", "timer elapsed running plan steps tools", Codex(||Event::Progress)),
    entry("Saved prompts", "/prompts", "F6", "templates reuse snippets fill fields", Open(||Event::SavedPrompts)),
    entry("Dictate locally", "/dictate", "F2", "microphone record voice transcribe speech audio whisper offline", Open(||Event::Dictate)),
    entry("Unsent drafts", "/drafts", "Ctrl Shift D", "recover restore saved messages", Open(||Event::Drafts)),
    entry("Search chat messages", "", "Ctrl Shift F", "find across chats history codex chatgpt", Target::Search),
    entry("Expand or restore draft", "", "Ctrl Shift Enter", "large editor composer multiline prompt", Open(||Event::ExpandDraft)),
    entry("Go back to previous chat", "", "Alt Left", "return history navigate", Open(||Event::Travel(true))),
    entry("Go forward to next chat", "", "Alt Right", "return history navigate", Open(||Event::Travel(false))),
    entry("Bookmarked replies", "/bookmarks", "F9", "saved favorite find labels", Open(||Event::Bookmarks(None))),
    entry("Jump to a message", "/jump", "Ctrl Shift N", "find my prompts", Open(||Event::Jump)),
    entry("Queued follow-ups", "/queue", "Ctrl Shift Q", "steer manage tasks", Codex(||Event::Flow(flow::Action::Open))),
    entry("Workspace files", "/files", "Ctrl Shift E", "search folder explorer project attach", Codex(||Event::Explore)),
    entry("Files from this chat", "/artifacts", "Ctrl Shift J", "save outputs images download attachments", Codex(||Event::ChatFiles)),
    entry("Open Canvas", "", "Ctrl Shift C", "edit documents code", Open(||Event::BlankCanvas)),
    entry("Preview a local file", "", "Ctrl P", "open image pdf video document", Open(||Event::ChoosePreview)),
    entry("Model and reasoning", "/model", "Ctrl Shift I", "effort switch", Codex(||Event::Adjust(model_picker::Action::Open))),
    entry("Usage and limits", "/usage", "Ctrl Shift P", "tokens activity remaining account allowance", Open(||Event::Stats(stats::Action::Open))),
    entry("Persistent goal", "/goal", "Ctrl Shift G", "task manage", Codex(||Event::Goal(goal::Action::Open))),
    entry("Delegated tasks", "/agents", "Ctrl Shift B", "subagents inspect messages", Codex(||Event::Agents(agents::Action::Open))),
    entry("Workspace terminal", "/terminal", "Ctrl `", "shell command interactive bash", Codex(||Event::Console(crate::console::Action::Open))),
    entry("Manage skills", "/skillslist", "Ctrl Shift S", "folder skills enable disable", Codex(||Event::Skills(crate::skill_manager::Action::Open))),
    entry("Background commands", "/terminals", "Ctrl Shift T", "shell running processes", Codex(||Event::Terminals(terminals::Action::Open))),
    entry("Git changes", "/changes", "Ctrl Shift H", "repository diff patches stage unstage commit", Codex(||Event::Changes)),
    entry("Git worktrees", "/worktrees", "", "checkout branch folder new chat", Codex(||Event::Worktrees)),
    entry("Code review options", "/review", "Ctrl Shift R", "git target", Codex(||Event::CodeReview(code_review::Action::Open))),
    entry("Chat memory", "/memory", "Ctrl Shift Y", "summary", Codex(||Event::Memory(chat_memory::Action::Open))),
    entry("MCP servers and tools", "/mcp", "Ctrl Shift M", "mention tool", Codex(||Event::Tools(tools::Action::Open(tools::Kind::Mcp)))),
    entry("MCP resources", "/resources", "", "browse data", Codex(||Event::Tools(tools::Action::Open(tools::Kind::Resources)))),
    entry("Connected apps", "/apps", "", "mention connectors", Codex(||Event::Tools(tools::Action::Open(tools::Kind::Apps)))),
    entry("Plugins and skills", "/plugins", "", "installed extensions", Codex(||Event::Tools(tools::Action::Open(tools::Kind::Plugins)))),
    entry("Select chats", "/manage", "F8", "multiple bulk mark read unread archive restore", Open(crate::management::batch::open)),
    entry("Organize Codex chats", "/sections", "Ctrl Shift O", "filter sidebar", Open(||Event::Sections(sections::Action::Open))),
    entry("Export chat to Markdown or PDF", "/export", "", "save copy conversation codex chatgpt", Open(||Event::ShowExport)),
    entry("New chat", "/new", "Ctrl N", "conversation", Open(||Event::New)),
    entry("Search tabs", "/tabs", "F10", "find open detached windows recently closed", Open(||Event::Tab(tabs::Action::Overview))),
    entry("Reopen closed tab", "", "Alt Shift T", "undo close last tab", Open(||Event::Tab(tabs::Action::Reopen(None)))),
    entry("Server queue", "/serverqueue", "", "pending submissions from other clients", Codex(||Event::Flow(flow::Action::Server(flow::server_queue::Action::Open)))),
    entry("New tab", "", "Ctrl T", "open another chat", Open(||Event::Tab(tabs::Action::New))),
    entry("Detach tab", "", "Ctrl Shift W", "move chat to a separate window", Open(||Event::Tab(tabs::Action::Detach(0)))),
    entry("Close tab", "", "Ctrl W", "close current chat tab", Open(||Event::Tab(tabs::Action::Close(0)))),
    entry("Remote and phone access", "", "", "mobile pair devices", Open(||Event::Remote(remote::Action::Open))),
    entry("Settings", "", "", "chat budgets workspace storage disk folder app alerts automatic updates remember last chat restart", Target::Settings),
    entry("Slash command guide", "/help", "", "list plan default compact fork status", Target::Help),
    entry("Mute or unmute this chat", "", "", "quiet notifications alerts banners", Open(crate::management::toggle_mute)),
    key("Change chat text size", "Ctrl + / Ctrl −", "zoom font larger smaller scroll"),
    key("Reset chat text size", "Ctrl 0", "zoom font"),
    key("Open actions", "F1 or Ctrl .", "palette shortcuts"),
    key("Toggle the sidebar", "Ctrl B", "history"),
    key("Filter chat titles", "Ctrl K", "search sidebar"),
    key("Go to tab 1–8 or the last tab", "Ctrl 1–8 / Ctrl 9", "switch numbered tabs"),
    key("Cycle through tabs or open tasks", "Ctrl Tab / Ctrl Shift Tab", "switch previous next"),
    key("Focus a question", "Ctrl Shift A", "answer"),
    key("Quote selected text in a reply", "Ctrl R", "message draft selection code"),
    key("Reconnect when offline", "Ctrl Shift L", "server"),
    key("Find in chat or preview", "Ctrl F", "search"),
    key("Next or previous match", "F3 / Shift F3", "search find"),
    key("Attach files", "Ctrl O", "add upload"),
    key("Manage draft attachments", "Alt O", "files inspect move reorder remove upload"),
    key("Paste files, images or text", "Ctrl V", "clipboard screenshot"),
    key("Mention a file or skill", "@ or $", "composer"),
    key("Recall prompts in this chat", "Alt ↑ / Alt ↓", "history draft"),
    key("Restore a recalled draft", "Esc", "prompt history"),
    key("Send or steer", "Enter", "message task"),
    key("Queue during a task", "Ctrl Enter", "follow-up"),
    key("Insert a line break", "Shift Enter", "new line"),
    key("Cycle Canvas documents", "Ctrl Page Up / Page Down", "switch"),
    key("Toggle Markdown preview", "Ctrl M", "canvas render source edit"),
    key("Find and replace in Canvas", "Ctrl H", "search"),
    key("Save a copy from Canvas", "Ctrl S", "export file"),
    key("Close a Canvas document", "Ctrl W", "tab"),
];

fn normalize(s: &str) -> String {
    s.to_lowercase()
        .replace(['+', '-'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn find(text: &str, web: bool, keys: bool) -> Vec<&'static Item> {
    let query = normalize(text);
    let mut hits = vec![];
    for item in ITEMS {
        let visible = if keys {
            !item.keys.is_empty()
        } else {
            match item.target {
                Target::Hint => false,
                Target::Codex(_) => !web,
                _ => true,
            }
        };
        if !visible {
            continue;
        }
        let title = normalize(item.title);
        let shortcut = normalize(item.keys);
        let command = item.slash.trim_start_matches('/');
        let score = if query.is_empty()
            || shortcut == query
            || title == query
            || item.slash == query
            || command == query
        {
            0
        } else if query.starts_with('/') {
            if !item.slash.starts_with(&query) {
                continue;
            }
            1
        } else if title.starts_with(&query) || command.starts_with(&query) {
            1
        } else if query.starts_with("ctrl ") {
            if !shortcut.contains(&query) {
                continue;
            }
            2
        } else {
            let terms = format!("{title} {shortcut} {command} {}", item.terms);
            if !query.split_whitespace().all(|word| terms.contains(word)) {
                continue;
            }
            3
        };
        hits.push((score, item));
    }
    hits.sort_by_key(|(score, _)| *score);
    hits.into_iter().map(|(_, item)| item).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_ranks_commands_chords_and_words() {
        let top = |text| find(text, false, false)[0].slash;
        assert_eq!(top("  /MoDeL "), "/model");
        assert_eq!(top("Ctrl+Shift+K"), "/tasks");
        assert_eq!(top("permission history"), "/activity");
        assert_eq!(top("reco draft"), "/drafts");
        assert!(find("ctrl k", false, false).is_empty());
        assert_eq!(find("ctrl k", false, true)[0].keys, "Ctrl K");
        assert_eq!(find("ctrl t", true, false)[0].title, "New tab");
        assert_eq!(find("move window", false, false)[0].title, "Detach tab");
        assert!(find("/tasks delete", false, false).is_empty());
    }
    #[test]
    fn guide_has_no_dispatch_and_web_excludes_codex_actions() {
        for web in [true, false] {
            let available = find("", web, false);
            assert!(available.iter().all(|x| !matches!(x.target, Target::Hint)));
            assert_eq!(available.iter().any(|x| x.slash == "/model"), !web);
            for item in &available {
                if !item.slash.is_empty() {
                    assert!(
                        crate::palette::COMMANDS
                            .iter()
                            .any(|(s, _)| *s == item.slash)
                    );
                    assert_eq!(find(item.slash, web, false)[0].title, item.title);
                }
            }
        }
        assert!(find("send", false, false).is_empty());
        assert!(!find("send", false, true).is_empty());
    }
}
