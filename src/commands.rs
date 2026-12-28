//! Composer commands for Codex chats. A mode change uses the backend's
//! collaboration preset. It never replaces the task with a synthesized prompt.
use crate::{press, ui};
use gtk::{gdk, glib, prelude::*};
use serde_json::{Value, json};

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Plan(String),
    Goal(String),
    Review(String),
    Default(String),
    New,
    Drafts,
    Tabs,
    ServerQueue,
    Actions,
    Activity,
    Approvals,
    Progress,
    Prompts,
    Dictate,
    Export,
    Sections,
    Manage,
    Help,
    Status,
    Usage,
    Resources,
    Model,
    Files,
    Artifacts,
    Agents,
    Queue,
    Jump,
    Bookmarks,
    Tasks,
    Changes,
    Worktrees,
    Memory,
    Terminals,
    Shell,
    SkillList,
    Mcp,
    Apps,
    Plugins,
    Skills,
    Fork,
    Diff,
    Compact,
}

/// Only consume complete commands. A path such as /plan/notes.md and a
/// sentence quoting a command must remain ordinary prompt text.
pub fn parse(prompt: &str) -> Option<Command> {
    let line = prompt.trim_start().strip_prefix('/')?;
    let (word, rest) = line.split_at(line.find(char::is_whitespace).unwrap_or(line.len()));
    let bare = rest.trim().is_empty();
    let task = || {
        if bare {
            return String::new();
        }
        // Strip the command separator, preserving indentation and trailing
        // whitespace when the task starts on a separate line.
        let tail = rest.trim_start_matches(|c: char| c.is_whitespace() && c != '\n');
        tail.strip_prefix('\n').unwrap_or(tail).to_owned()
    };
    match word {
        "plan" => Some(Command::Plan(task())),
        "goal" => Some(Command::Goal(task())),
        "review" => Some(Command::Review(task())),
        "default" => Some(Command::Default(task())),
        "diff" if bare => Some(Command::Diff),
        "usage" if bare => Some(Command::Usage),
        "resources" if bare => Some(Command::Resources),
        "status" if bare => Some(Command::Status),
        "model" if bare => Some(Command::Model),
        "files" if bare => Some(Command::Files),
        "artifacts" if bare => Some(Command::Artifacts),
        "drafts" if bare => Some(Command::Drafts),
        "tabs" if bare => Some(Command::Tabs),
        "serverqueue" if bare => Some(Command::ServerQueue),
        "actions" if bare => Some(Command::Actions),
        "activity" if bare => Some(Command::Activity),
        "approvals" if bare => Some(Command::Approvals),
        "progress" if bare => Some(Command::Progress),
        "prompts" if bare => Some(Command::Prompts),
        "dictate" if bare => Some(Command::Dictate),
        "export" if bare => Some(Command::Export),
        "sections" if bare => Some(Command::Sections),
        "manage" if bare => Some(Command::Manage),
        "tasks" if bare => Some(Command::Tasks),
        "jump" if bare => Some(Command::Jump),
        "bookmarks" if bare => Some(Command::Bookmarks),
        "queue" if bare => Some(Command::Queue),
        "agents" if bare => Some(Command::Agents),
        "changes" if bare => Some(Command::Changes),
        "worktrees" if bare => Some(Command::Worktrees),
        "memory" if bare => Some(Command::Memory),
        "skillslist" if bare => Some(Command::SkillList),
        "terminal" if bare => Some(Command::Shell),
        "terminals" if bare => Some(Command::Terminals),
        "mcp" if bare => Some(Command::Mcp),
        "apps" if bare => Some(Command::Apps),
        "plugins" if bare => Some(Command::Plugins),
        "skills" if bare => Some(Command::Skills),
        "fork" if bare => Some(Command::Fork),
        "help" if bare => Some(Command::Help),
        "compact" if bare => Some(Command::Compact),
        "new" | "clear" if bare => Some(Command::New),
        _ => None,
    }
}

/// TurnStartParams requires the backend model ID, including on exit from
/// Plan. Null developer_instructions selects the server's own preset.
/// Returning false lets the caller retain the draft if no model is known.
pub fn plan_params(args: &mut Value, model: &str, effort: Option<&str>, plan: bool) -> bool {
    let model = model.trim();
    if model.is_empty() || !args.is_object() {
        return false;
    }
    let effort = effort.map(str::trim).filter(|s| !s.is_empty());
    args["collaborationMode"] = json!({
        "mode": if plan { "plan" } else { "default" },
        "settings": {
            "model": model,
            "reasoning_effort": effort,
            "developer_instructions": null
        }
    });
    true
}

pub fn help(parent: &gtk::ApplicationWindow) {
    let window = gtk::Window::builder()
        .title("Codex commands")
        .transient_for(parent)
        .modal(true)
        .destroy_with_parent(true)
        .default_width(534)
        .build();
    let body = gtk::Box::new(gtk::Orientation::Vertical, 14);
    body.set_margin_top(18);
    body.set_margin_bottom(18);
    body.set_margin_start(20);
    body.set_margin_end(20);
    body.append(&ui::label("CODEX   /   COMMANDS", "section"));

    let grid = gtk::Grid::builder()
        .column_spacing(18)
        .row_spacing(12)
        .margin_top(14)
        .margin_bottom(14)
        .margin_start(16)
        .margin_end(22)
        .build();
    for (row, &(command, description)) in crate::palette::COMMANDS.iter().enumerate() {
        let name = ui::label(command, "section");
        name.set_valign(gtk::Align::Start);
        name.set_selectable(true);
        let text = ui::label(description, "");
        text.set_wrap(true);
        text.set_hexpand(true);
        text.set_max_width_chars(43);
        grid.attach(&name, 0, row as i32, 1, 1);
        grid.attach(&text, 1, row as i32, 1, 1);
    }
    let scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_height(325)
        .propagate_natural_height(true)
        .child(&grid)
        .build();
    body.append(&press::plate(&scroll, &grid, press::Style::Panel));
    let example = ui::label(
        "Add a task after /plan or /default to send it immediately.",
        "minor",
    );
    example.set_wrap(true);
    body.append(&example);
    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let sample = ui::label("/plan Check the build failure", "title");
    sample.set_selectable(true);
    sample.set_hexpand(true);
    footer.append(&sample);
    let close = gtk::Button::new();
    press::key(&close, &ui::label("CLOSE", "action"), press::Style::Key);
    let weak = window.downgrade();
    close.connect_clicked(move |_| {
        if let Some(window) = weak.upgrade() {
            window.close();
        }
    });
    footer.append(&close);
    body.append(&footer);
    window.set_child(Some(&body));
    let keys = gtk::EventControllerKey::new();
    let weak = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape
            && let Some(window) = weak.upgrade()
        {
            window.close();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(keys);
    close.grab_focus();
    window.present();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_with_and_without_tasks() {
        assert_eq!(parse("/plan"), Some(Command::Plan(String::new())));
        assert_eq!(parse("/goal"), Some(Command::Goal(String::new())));
        assert_eq!(
            parse("/goal fix bugs"),
            Some(Command::Goal("fix bugs".into()))
        );
        assert_eq!(parse("/goal/file"), None);
        assert_eq!(parse("/review/notes"), None);
        assert_eq!(parse("/review"), Some(Command::Review(String::new())));
        assert_eq!(
            parse("/review check parser"),
            Some(Command::Review("check parser".into()))
        );
        assert_eq!(parse("/default  "), Some(Command::Default(String::new())));
        assert_eq!(
            parse("/plan   Sprawdź zapis"),
            Some(Command::Plan("Sprawdź zapis".into()))
        );
        assert_eq!(
            parse("/default\n  a\n  b\n"),
            Some(Command::Default("  a\n  b\n".into()))
        );
        assert_eq!(
            parse("/plan\r\n  keep tabs\t"),
            Some(Command::Plan("  keep tabs\t".into()))
        );
    }

    #[test]
    fn paths_and_unknown_commands_stay_literal() {
        for input in [
            "/tmp/out.pdf",
            "/plan/one",
            "run /plan",
            "/planner",
            "/new draft",
            "/help me",
            "/apps/src",
            "/export chat",
            "/sections/project",
            "/plugins/tool",
            "/drafts/file",
            "/terminals and logs",
            "/mcp local",
            "/compact\nkeep this",
            "//plan",
        ] {
            assert_eq!(parse(input), None);
        }
        assert_eq!(parse("/diff"), Some(Command::Diff));
        assert_eq!(parse("/help"), Some(Command::Help));
        assert_eq!(parse("/compact"), Some(Command::Compact));
        assert_eq!(parse("/new"), Some(Command::New));
        assert_eq!(parse("/clear"), Some(Command::New));
    }

    #[test]
    fn switching_modes_keeps_the_request_and_uses_builtin_instructions() {
        let mut args = json!({"input":[{"type":"text","text":"unchanged"}],"approvalsReviewer":"auto_review","threadId":"t"});
        let before = args.clone();
        assert!(!plan_params(&mut args, "  ", None, true));
        assert_eq!(args, before);
        assert!(plan_params(&mut args, "actual-model", Some("high"), true));
        assert_eq!(
            args["collaborationMode"],
            json!({
                "mode":"plan","settings":{"model":"actual-model","reasoning_effort":"high","developer_instructions":null}
            })
        );
        assert!(plan_params(&mut args, "actual-model", None, false));
        assert_eq!(
            args["collaborationMode"],
            json!({
                "mode":"default","settings":{"model":"actual-model","reasoning_effort":null,"developer_instructions":null}
            })
        );
        args.as_object_mut().unwrap().remove("collaborationMode");
        assert_eq!(args, before);
    }
}
