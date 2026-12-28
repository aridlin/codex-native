//! MCP form elicitations. No WebView, external resources or inferred answers.
//! The negative replies carry no field values, even after the user edits them.
use crate::{
    Event, Sender, emit, press,
    questions::{action, wrap},
    ui,
};
use gtk::{
    Orientation::{Horizontal, Vertical},
    glib,
    prelude::*,
};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    collections::HashSet,
    rc::Rc,
    time::{Duration, Instant},
};

const MAX_TEXT: usize = 4096;
const MAX_FIELDS: usize = 16;
const MAX_CHOICES: usize = 64;

pub fn cancel() -> Value {
    json!({"action":"cancel"})
}

struct Form {
    origin: String,
    message: String,
    fields: Vec<Field>,
}
struct Field {
    key: String,
    title: String,
    description: String,
    required: bool,
    kind: Kind,
    default: Value,
}
type Choices = Vec<(String, Value)>;
enum Kind {
    Text {
        min: usize,
        max: usize,
        format: String,
    },
    Number {
        whole: bool,
        min: Option<f64>,
        max: Option<f64>,
    },
    Single(Choices),
    Multi {
        choices: Choices,
        min: usize,
        max: usize,
    },
}

fn clean(s: &str, limit: usize) -> bool {
    s.len() <= limit
        && !s.chars().any(|c| {
            (c.is_control() && c != '\n' && c != '\t')
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn secret_request(s: &str) -> bool {
    let folded: String = s
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    [
        "password",
        "passphrase",
        "passcode",
        "privatekey",
        "apikey",
        "accesskey",
        "secret",
        "authtoken",
        "accesstoken",
        "refreshtoken",
        "bearertoken",
        "sessioncookie",
        "sessiontoken",
        "logincode",
        "signincode",
        "securitykey",
        "credential",
        "verificationcode",
        "onetimecode",
        "recoverycode",
        "securitycode",
        "creditcard",
        "cardnumber",
        "cvv",
        "2facode",
        "mfacode",
    ]
    .iter()
    .any(|word| folded.contains(word))
        || s.split(|c: char| !c.is_ascii_alphanumeric()).any(|part| {
            matches!(
                part.to_ascii_lowercase().as_str(),
                "token" | "otp" | "pin" | "pwd" | "authorization" | "totp"
            )
        })
}

fn label(v: &Value, limit: usize) -> Option<&str> {
    v.as_str()
        .filter(|s| clean(s, limit) && !s.contains(['\n', '\t']) && !s.trim().is_empty())
}

fn optional(v: &Value, limit: usize) -> Option<&str> {
    if v.is_null() {
        Some("")
    } else {
        v.as_str().filter(|s| clean(s, limit))
    }
}

fn keys(v: &Value, allowed: &[&str]) -> Option<()> {
    v.as_object()?
        .keys()
        .all(|k| allowed.contains(&k.as_str()))
        .then_some(())
}

fn bounds(v: &Value, low: &str, high: &str, cap: usize) -> Option<(usize, usize)> {
    let read = |key: &str, fallback| {
        if v[key].is_null() {
            Some(fallback)
        } else {
            usize::try_from(v[key].as_u64()?).ok()
        }
    };
    let min = read(low, 0)?;
    let max = read(high, cap)?.min(cap);
    (min <= max).then_some((min, max))
}

fn choices(schema: &Value, titled: &str) -> Option<Choices> {
    let named = schema.get(titled).is_some();
    let options = schema[if named { titled } else { "enum" }].as_array()?;
    if options.is_empty() || options.len() > MAX_CHOICES {
        return None;
    }
    let names = if schema["enumNames"].is_null() {
        None
    } else {
        Some(
            schema["enumNames"]
                .as_array()
                .filter(|v| v.len() == options.len())?,
        )
    };
    let mut seen = HashSet::new();
    options
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let (value, title) = if named {
                keys(item, &["const", "title"])?;
                (label(&item["const"], 128)?, label(&item["title"], 128)?)
            } else {
                let value = label(item, 128)?;
                (
                    value,
                    match names {
                        Some(names) => label(&names[i], 128)?,
                        None => value,
                    },
                )
            };
            if !seen.insert(value) || sensitive_value(value) {
                return None;
            }
            // Display the actual submitted value even when an option has a friendly title.
            let text = if title == value {
                value.into()
            } else {
                format!("{title}  ·  {value}")
            };
            Some((text, json!(value)))
        })
        .collect()
}

impl Kind {
    fn parse(v: &Value) -> Option<Self> {
        let allow = |extra: &[&str]| {
            v.as_object()?
                .keys()
                .all(|k| {
                    matches!(k.as_str(), "type" | "title" | "description" | "default")
                        || extra.contains(&k.as_str())
                })
                .then_some(())
        };
        Some(match v["type"].as_str()? {
            "boolean" => {
                allow(&[])?;
                Self::Single(vec![
                    ("Yes".into(), json!(true)),
                    ("No".into(), json!(false)),
                ])
            }
            "string" if v.get("enum").is_some() || v.get("oneOf").is_some() => {
                if v.get("oneOf").is_some() {
                    allow(&["oneOf"])?;
                } else {
                    allow(&["enum", "enumNames"])?;
                }
                Self::Single(choices(v, "oneOf")?)
            }
            "array" => {
                allow(&["items", "minItems", "maxItems"])?;
                let items = &v["items"];
                if items.get("anyOf").is_some() {
                    keys(items, &["anyOf"])?;
                } else {
                    keys(items, &["type", "enum"])?;
                    if items["type"] != "string" {
                        return None;
                    }
                }
                let choices = choices(items, "anyOf")?;
                let (min, max) = bounds(v, "minItems", "maxItems", choices.len())?;
                Self::Multi { choices, min, max }
            }
            "integer" | "number" => {
                allow(&["minimum", "maximum"])?;
                let bound = |v: &Value| {
                    if v.is_null() {
                        Some(None)
                    } else {
                        Some(Some(v.as_f64()?))
                    }
                };
                let (min, max) = (bound(&v["minimum"])?, bound(&v["maximum"])?);
                if min.zip(max).is_some_and(|(lo, hi)| lo > hi) {
                    return None;
                }
                Self::Number {
                    whole: v["type"] == "integer",
                    min,
                    max,
                }
            }
            "string" => {
                allow(&["minLength", "maxLength", "format"])?;
                let (min, max) = bounds(v, "minLength", "maxLength", MAX_TEXT)?;
                let format = optional(&v["format"], 16)?;
                if !matches!(format, "" | "uri" | "email" | "date" | "date-time") {
                    return None;
                }
                Self::Text {
                    min,
                    max,
                    format: format.into(),
                }
            }
            _ => return None,
        })
    }

    fn validate(&self, v: &Value) -> Result<(), String> {
        match self {
            Self::Text { min, max, format } => {
                let s = v.as_str().ok_or("Enter text.")?;
                if !(*min..=*max).contains(&s.chars().count()) {
                    return Err(format!("Use {min}–{max} characters."));
                }
                if !clean(s, MAX_TEXT * 4) || s.contains(['\n', '\t']) || sensitive_value(s) {
                    return Err("Use a single line without credentials.".into());
                }
                let compact = !s.chars().any(char::is_whitespace);
                match format.as_str() {
                    "email"
                        if !compact
                            || !s.split_once('@').is_some_and(|(a, b)| {
                                !a.is_empty() && !b.is_empty() && !b.contains('@')
                            }) =>
                    {
                        return Err("Enter an email address.".into());
                    }
                    "uri"
                        if !compact
                            || !glib::Uri::parse(s, glib::UriFlags::empty())
                                .is_ok_and(|uri| uri.userinfo().is_none()) =>
                    {
                        return Err("Enter a complete URI without credentials.".into());
                    }
                    "date" if !date(s) => return Err("Use YYYY-MM-DD.".into()),
                    "date-time"
                        if !s.get(..10).is_some_and(date)
                            || s.as_bytes().get(10) != Some(&b'T')
                            || glib::DateTime::from_iso8601(s, None).is_err() =>
                    {
                        return Err(
                            "Use a date and time with a zone, e.g. 2026-04-15T09:00:00Z.".into(),
                        );
                    }
                    _ => {}
                }
            }
            Self::Number { whole, min, max } => {
                let n = v.as_f64().ok_or("Enter a number.")?;
                if *whole && ((!v.is_i64() && !v.is_u64()) || n.abs() > 9_007_199_254_740_991.) {
                    return Err("Enter a whole number within ±9,007,199,254,740,991.".into());
                }
                if let Some(lo) = min
                    && n < *lo
                {
                    return Err(format!("Minimum is {lo}."));
                }
                if let Some(hi) = max
                    && n > *hi
                {
                    return Err(format!("Maximum is {hi}."));
                }
            }
            Self::Single(options) => {
                if !options.iter().any(|(_, value)| v == value) {
                    return Err("Choose one option.".into());
                }
            }
            Self::Multi { choices, min, max } => {
                let values = v.as_array().ok_or("Choose options.")?;
                let mut seen = HashSet::new();
                if !(*min..=*max).contains(&values.len())
                    || values
                        .iter()
                        .any(|v| !seen.insert(v) || !choices.iter().any(|(_, value)| v == value))
                {
                    return Err(format!("Choose {min}–{max} options."));
                }
            }
        }
        Ok(())
    }
}

fn sensitive_value(s: &str) -> bool {
    let s = s.trim().to_ascii_lowercase();
    if s.contains("://")
        && glib::Uri::parse(&s, glib::UriFlags::empty()).is_ok_and(|uri| uri.userinfo().is_some())
    {
        return true;
    }
    [
        "bearer ",
        "sk-",
        "ghp_",
        "github_pat_",
        "-----begin ",
        "eyj",
    ]
    .iter()
    .any(|prefix| s.starts_with(prefix))
        || [
            "password=",
            "access_token=",
            "api_key=",
            "apikey=",
            "client_secret=",
            "token=",
        ]
        .iter()
        .any(|k| s.contains(k))
}

fn date(s: &str) -> bool {
    s.len() == 10
        && s.as_bytes()[4] == b'-'
        && s.as_bytes()[7] == b'-'
        && glib::DateTime::from_iso8601(&format!("{s}T00:00:00Z"), None).is_ok()
}

impl Form {
    fn parse(p: &Value) -> Option<Self> {
        if !matches!(p["mode"].as_str()?, "form" | "openai/form" | "openaiForm") {
            return None;
        }
        let server = label(&p["serverName"], 100)?;
        let origin = if p["environmentId"].is_null() {
            server.to_owned()
        } else {
            format!("{server}  ·  {}", label(&p["environmentId"], 100)?)
        };
        let message = p["message"].as_str()?;
        if !clean(message, 2048)
            || message.trim().is_empty()
            || secret_request(message)
            || sensitive_value(message)
        {
            return None;
        }
        let schema = &p["requestedSchema"];
        keys(schema, &["type", "properties", "required", "$schema"])?;
        optional(&schema["$schema"], 512)?;
        if schema["type"] != "object" {
            return None;
        }
        let props = schema["properties"].as_object()?;
        if props.len() > MAX_FIELDS {
            return None;
        }
        let mut required = HashSet::new();
        if !schema["required"].is_null() {
            for item in schema["required"].as_array()? {
                let key = item.as_str()?;
                if !props.contains_key(key) || !required.insert(key) {
                    return None;
                }
            }
        }
        let mut fields = Vec::new();
        let mut count = 0;
        for (key, v) in props {
            let title = optional(&v["title"], 128)?;
            let description = optional(&v["description"], 600)?;
            if key.trim().is_empty()
                || !clean(key, 96)
                || key.contains(['\t', '\n'])
                || [key.as_str(), title, description]
                    .iter()
                    .any(|s| secret_request(s) || sensitive_value(s))
            {
                return None;
            }
            let kind = Kind::parse(v)?;
            count += match &kind {
                Kind::Single(opts) | Kind::Multi { choices: opts, .. } => opts.len(),
                _ => 0,
            };
            if count > 128 {
                return None;
            }
            if !v["default"].is_null() {
                kind.validate(&v["default"]).ok()?;
            }
            fields.push(Field {
                key: key.clone(),
                title: if title.trim().is_empty() {
                    key.clone()
                } else if title.eq_ignore_ascii_case(key) {
                    title.to_owned()
                } else {
                    format!("{title} · {key}")
                },
                description: description.into(),
                required: required.contains(key.as_str()),
                kind,
                default: v["default"].clone(),
            });
        }
        Some(Self {
            origin,
            message: message.into(),
            fields,
        })
    }
}

type Activity = Rc<Cell<Option<Instant>>>;

enum Editor {
    Text(gtk::Entry),
    Buttons(Vec<gtk::CheckButton>),
}

impl Field {
    fn build(&self, body: &gtk::Box, activity: &Activity) -> Editor {
        let marker = if self.required {
            "Required"
        } else {
            "Optional"
        };
        body.append(&wrap(&format!("{}   ·   {marker}", self.title), "section"));
        if !self.description.is_empty() {
            body.append(&wrap(&self.description, "minor"));
        }
        match &self.kind {
            Kind::Text { .. } | Kind::Number { .. } => {
                let edit = gtk::Entry::new();
                edit.set_hexpand(true);
                edit.set_max_length((MAX_TEXT + 1) as i32);
                edit.update_property(&[gtk::accessible::Property::Label(&self.title)]);
                let hint = match &self.kind {
                    Kind::Number { whole, min, max } => {
                        let mut hint = if *whole {
                            "Whole number".to_owned()
                        } else {
                            "Number".to_owned()
                        };
                        if let Some(lo) = min {
                            hint.push_str(&format!("  ·  min {lo}"));
                        }
                        if let Some(hi) = max {
                            hint.push_str(&format!("  ·  max {hi}"));
                        }
                        hint
                    }
                    Kind::Text { min, max, format } => {
                        let value = match format.as_str() {
                            "email" => "name@example.com",
                            "date" => "YYYY-MM-DD",
                            "date-time" => "YYYY-MM-DDThh:mm:ssZ",
                            "uri" => "https://example.com",
                            _ => "Enter text",
                        };
                        if *min == 0 && *max == MAX_TEXT {
                            value.to_owned()
                        } else {
                            format!("{value}  ·  {min}–{max} characters")
                        }
                    }
                    _ => unreachable!(),
                };
                edit.set_placeholder_text(Some(&hint));
                if !self.default.is_null() {
                    if let Some(value) = self.default.as_str() {
                        edit.set_text(value);
                    } else {
                        edit.set_text(&self.default.to_string());
                    }
                }
                let clock = activity.clone();
                edit.connect_changed(move |_| clock.set(Some(Instant::now())));
                body.append(&press::plate(&edit, &edit, press::Style::Field));
                Editor::Text(edit)
            }
            Kind::Single(options)
            | Kind::Multi {
                choices: options, ..
            } => {
                let multi = matches!(self.kind, Kind::Multi { .. });
                if let Kind::Multi { min, max, .. } = &self.kind {
                    body.append(&wrap(&format!("Choose {min}–{max} options."), "minor"));
                }
                let mut buttons: Vec<gtk::CheckButton> = Vec::new();
                for (title, value) in options {
                    let button = gtk::CheckButton::new();
                    button.set_child(Some(&wrap(title, "")));
                    if !multi && let Some(first) = buttons.first() {
                        button.set_group(Some(first));
                    }
                    let selected = if multi {
                        self.default
                            .as_array()
                            .is_some_and(|values| values.contains(value))
                    } else {
                        &self.default == value
                    };
                    button.set_active(selected);
                    let clock = activity.clone();
                    button.connect_toggled(move |_| clock.set(Some(Instant::now())));
                    body.append(&button);
                    buttons.push(button);
                }
                if !multi && !self.required {
                    let reset = gtk::CheckButton::with_label("Leave out");
                    reset.set_group(buttons.first());
                    reset.set_active(self.default.is_null());
                    let clock = activity.clone();
                    reset.connect_toggled(move |_| clock.set(Some(Instant::now())));
                    body.append(&reset);
                }
                Editor::Buttons(buttons)
            }
        }
    }

    fn read(&self, editor: &Editor) -> Result<Option<Value>, String> {
        let value = match (&self.kind, editor) {
            (Kind::Text { .. } | Kind::Number { .. }, Editor::Text(entry)) => {
                let s = entry.text();
                if s.trim().is_empty() {
                    None
                } else if matches!(self.kind, Kind::Number { .. }) {
                    let number = s
                        .trim()
                        .parse::<serde_json::Number>()
                        .map_err(|_| "Enter a number using a decimal point.")?;
                    Some(Value::Number(number))
                } else {
                    Some(json!(s.as_str()))
                }
            }
            (Kind::Single(options), Editor::Buttons(buttons)) => buttons
                .iter()
                .position(|b| b.is_active())
                .map(|i| options[i].1.clone()),
            (Kind::Multi { choices, .. }, Editor::Buttons(buttons)) => {
                let values: Vec<_> = buttons
                    .iter()
                    .zip(choices)
                    .filter(|(b, _)| b.is_active())
                    .map(|(_, (_, v))| v.clone())
                    .collect();
                (self.required || !values.is_empty()).then_some(Value::Array(values))
            }
            _ => return Err("Unsupported field.".into()),
        };
        match &value {
            None if self.required => return Err("Please fill in this field.".into()),
            Some(v) => self.kind.validate(v)?,
            None => (),
        }
        Ok(value)
    }
}

fn content(inputs: &[(Field, Editor)]) -> Result<Value, (usize, String)> {
    let mut result = serde_json::Map::new();
    for (i, (field, editor)) in inputs.iter().enumerate() {
        match field.read(editor) {
            Err(why) => return Err((i, format!("{} · {why}", field.key))),
            Ok(Some(value)) => {
                result.insert(field.key.clone(), value);
            }
            Ok(None) => {}
        }
    }
    Ok(json!({"action":"accept","content":result}))
}

// Editing gives the user five minutes of inactivity before cancellation.
// A queued or unattended form never leaves the turn waiting indefinitely.
fn remaining(start: Instant, activity: Option<Instant>, now: Instant) -> u64 {
    let (since, limit) = match activity {
        Some(time) => (time, 300u64),
        None => (start, 30u64),
    };
    limit.saturating_sub(now.saturating_duration_since(since).as_secs())
}

pub fn panel(tx: &Sender, id: &Value, params: &Value) -> Option<gtk::Box> {
    let form = Form::parse(params)?;
    let panel = gtk::Box::new(Vertical, 5);
    let heading = gtk::Box::new(Horizontal, 6);
    let origin = wrap(&format!("MCP FORM   /   {}", form.origin), "section");
    origin.set_tooltip_text(Some(&form.origin));
    heading.append(&origin);
    let more = ui::label("Scroll to review ↓", "minor");
    more.set_visible(false);
    heading.append(&more);
    panel.append(&heading);
    panel.append(&wrap(
        "Accept sends all filled fields to this server. Never enter passwords, sign-in codes or keys.",
        "minor",
    ));
    let body = gtk::Box::new(Vertical, 5);
    let message = wrap(&form.message, "title");
    message.set_selectable(true);
    body.append(&message);
    let activity = Rc::new(Cell::new(None));
    let inputs: Vec<_> = form
        .fields
        .into_iter()
        .map(|field| {
            let widget = field.build(&body, &activity);
            (field, widget)
        })
        .collect();
    let scroll = gtk::ScrolledWindow::builder()
        .child(&body)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .max_content_height(174)
        .propagate_natural_height(true)
        .build();
    panel.append(&scroll);
    let adjust = scroll.vadjustment();
    let update = move |a: &gtk::Adjustment| {
        more.set_visible(a.upper() > a.value() + a.page_size() + 1.);
    };
    adjust.connect_changed(update.clone());
    adjust.connect_value_changed(update);
    let error = wrap("", "error");
    error.set_visible(false);
    panel.append(&error);

    let buttons = gtk::Box::new(Horizontal, 6);
    let note = ui::short("Cancel in 30s");
    note.add_css_class("minor");
    buttons.append(&note);
    let tx = tx.clone();
    let id = id.clone();
    let once = Rc::new(Cell::new(false));
    let answer = move |result: Value| {
        if !once.replace(true) {
            emit(&tx, Event::Answer(id.clone(), result));
        }
    };
    for (caption, result) in [
        ("CANCEL", cancel()),
        ("DECLINE", json!({"action":"decline"})),
    ] {
        let button = action(caption, press::Style::Key);
        let send = answer.clone();
        button.connect_clicked(move |_| send(result.clone()));
        buttons.append(&button);
    }
    let accept = action("ACCEPT", press::Style::Primary);
    let send = answer.clone();
    let touched = activity.clone();
    accept.connect_clicked(move |_| match content(&inputs) {
        Ok(result) => send(result),
        Err((i, reason)) => {
            touched.set(Some(Instant::now()));
            error.set_text(&reason);
            error.set_visible(true);
            match &inputs[i].1 {
                Editor::Text(field) => {
                    field.grab_focus();
                }
                Editor::Buttons(fields) => {
                    fields[0].grab_focus();
                }
            }
        }
    });
    buttons.append(&accept);
    panel.append(&buttons);
    let note = note.downgrade();
    let start = Instant::now();
    glib::timeout_add_local(Duration::from_millis(500), move || {
        let Some(label) = note.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let left = remaining(start, activity.get(), Instant::now());
        if left == 0 {
            answer(cancel());
            return glib::ControlFlow::Break;
        }
        label.set_text(&format!("Cancel in {left}s"));
        glib::ControlFlow::Continue
    });
    Some(panel)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(schema: Value) -> Value {
        json!({"mode":"form","serverName":"Fixture","message":"Choose export options",
            "requestedSchema":{"type":"object","properties":{"choice":schema},"required":["choice"]}})
    }

    #[test]
    fn supported_forms_keep_required_fields_and_wire_values() {
        let mut p = request(json!({"type":"string","enum":["pdf","odt"],
            "enumNames":["Printed","Editable"],"default":"odt"}));
        p["requestedSchema"]["properties"]["copies"] = json!({"type":"integer"});
        for mode in ["form", "openai/form", "openaiForm"] {
            p["mode"] = json!(mode);
            let f = Form::parse(&p).unwrap();
            let choice = f.fields.iter().find(|f| f.key == "choice").unwrap();
            assert!(choice.required);
            assert!(f.fields.iter().any(|f| !f.required && f.key == "copies"));
            let Kind::Single(opts) = &choice.kind else {
                panic!("expected options")
            };
            assert_eq!(opts[1].1, "odt");
            assert!(opts[1].0.contains("Editable") && opts[1].0.contains("odt"));
            assert!(choice.kind.validate(&json!("Editable")).is_err());
        }
    }

    #[test]
    fn boolean_and_titled_single_and_multi_choices_are_typed() {
        let yes = Kind::parse(&json!({"type":"boolean"})).unwrap();
        assert!(yes.validate(&json!(false)).is_ok());
        assert!(yes.validate(&json!("false")).is_err());
        let opts = json!([{"const":"a","title":"A"},{"const":"b","title":"B"}]);
        let single = Kind::parse(&json!({"type":"string","oneOf":opts})).unwrap();
        assert!(single.validate(&json!("a")).is_ok());
        assert!(single.validate(&json!("A")).is_err());
        for items in [
            json!({"type":"string","enum":["a","b"]}),
            json!({"anyOf":opts}),
        ] {
            let multi =
                Kind::parse(&json!({"type":"array","items":items,"minItems":1,"maxItems":2}))
                    .unwrap();
            assert!(multi.validate(&json!(["b", "a"])).is_ok());
            for bad in [json!([]), json!(["b", "b"]), json!(["c"]), json!("b")] {
                assert!(multi.validate(&bad).is_err());
            }
        }
    }

    #[test]
    fn numeric_ranges_reject_fractions_for_integers_and_text_for_numbers() {
        let n = Kind::parse(&json!({"type":"number","minimum":-1,"maximum":2})).unwrap();
        for ok in [json!(-1), json!(1.25), json!(2)] {
            assert!(n.validate(&ok).is_ok());
        }
        for bad in [json!(-1.1), json!(3), json!("1"), json!(null)] {
            assert!(n.validate(&bad).is_err());
        }
        let whole = Kind::parse(&json!({"type":"integer"})).unwrap();
        assert!(whole.validate(&json!(2.5)).is_err());
        assert!(whole.validate(&json!(-3)).is_ok());
    }

    #[test]
    fn text_validation_counts_characters_and_checks_format_without_fetching() {
        let s = Kind::parse(&json!({"type":"string","minLength":1,"maxLength":2})).unwrap();
        assert!(s.validate(&json!("ż界")).is_ok());
        assert!(s.validate(&json!("abc")).is_err());
        for (format, good, bad) in [
            (
                "uri",
                "https://example.test/items",
                "https://name:pass@example.test",
            ),
            ("email", "a@example.test", "a@@example.test"),
            ("date", "2024-02-29", "2025-02-29"),
            ("date-time", "2024-01-01T10:15:00Z", "2024-01-01T10:15:00"),
        ] {
            let k = Kind::parse(&json!({"type":"string","format":format})).unwrap();
            assert!(k.validate(&json!(good)).is_ok(), "{format}");
            assert!(k.validate(&json!(bad)).is_err(), "{format}");
        }
    }

    #[test]
    fn ambiguous_unbounded_or_credential_requests_fail_closed() {
        for field in [
            json!({"type":"object"}),
            json!({"type":"string","pattern":"unsafe"}),
            json!({"type":"string","format":"password"}),
            json!({"type":"string","title":"API key"}),
            json!({"type":"string","enum":["a","a"]}),
            json!({"type":"boolean","default":"yes"}),
            json!({"type":"string","enum":["a"],"enumNames":[]}),
            json!({"type":"string","minLength":MAX_TEXT + 1}),
            json!({"type":"array","items":{"type":"integer"}}),
            json!({"type":"number","minimum":2,"maximum":1}),
        ] {
            assert!(Form::parse(&request(field)).is_none());
        }
        let mut p = request(json!({"type":"string"}));
        p["mode"] = json!("url");
        assert!(Form::parse(&p).is_none());
        p["mode"] = json!("form");
        p["requestedSchema"]["required"] = json!(["absent"]);
        assert!(Form::parse(&p).is_none());
    }

    #[test]
    fn untouched_and_idle_requests_only_time_out_to_cancel() {
        let start = Instant::now();
        let at = |n| start + Duration::from_secs(n);
        assert_eq!(remaining(start, None, at(29)), 1);
        assert_eq!(remaining(start, None, at(30)), 0);
        assert_eq!(remaining(start, Some(at(10)), at(30)), 280);
        assert_eq!(remaining(start, Some(at(10)), at(310)), 0);
        assert_eq!(cancel(), json!({"action":"cancel"}));
    }
}
