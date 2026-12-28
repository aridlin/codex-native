// Stable releases only. This updater is inert unless the running executable
// itself occupies the single supported per-user installation path.
use gtk::{gio, glib, prelude::*};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const LATEST: &str = "https://github.com/aridlin/codex-native/releases/latest/download/SHA256SUMS";
const DOWNLOAD: &str = "https://github.com/aridlin/codex-native/releases/download";
const ASSET: &str = "codex-native-linux-x86_64";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX: u64 = 64 * 1024 * 1024;
const DAY: u64 = 86400;
const HOUR: u64 = 3600;
const LIMITED: &str = "GitHub’s public update feed is rate limited.";
const INVALID: &str = "Release metadata incomplete or invalid. No update installed.";
const NETWORK: &str = "Cannot reach the GitHub release. Try again later.";
const INSTALL: &str = "Could not replace the installed executable. Check its permissions.";
const PREFS: &str = "Could not save update preferences.";
type Result<T> = std::result::Result<T, &'static str>;

fn target() -> PathBuf {
    glib::home_dir().join(".local/lib/codex-native/codex-native")
}

pub(crate) fn installed() -> bool {
    if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        return false;
    }
    let path = target();
    std::env::current_exe().is_ok_and(|exe| exe == path)
        && fs::canonicalize(&path).is_ok_and(|real| real == path)
        && path
            .parent()
            .and_then(|d| fs::metadata(d).ok())
            .is_some_and(|d| d.mode() & 0o022 == 0)
}

#[derive(Debug)]
struct Release {
    tag: String,
    url: String,
    size: u64,
    digest: String,
}

fn version(s: &str) -> Result<[u64; 3]> {
    let mut parts = s.split('.');
    let mut result = [0; 3];
    for part in &mut result {
        let v = parts.next().ok_or(INVALID)?;
        if v.len() > 1 && v.starts_with('0') || !v.bytes().all(|b| b.is_ascii_digit()) {
            return Err(INVALID);
        }
        *part = v.parse().map_err(|_| INVALID)?;
    }
    if parts.next().is_some() {
        return Err(INVALID);
    }
    Ok(result)
}

// The stable download link must resolve to our exact tagged asset.
// The redirect is data, never a URL to request without validation.
fn latest_tag(location: &str) -> Result<&str> {
    let path = location
        .strip_prefix(DOWNLOAD)
        .and_then(|s| s.strip_prefix('/'))
        .and_then(|s| s.strip_suffix("/SHA256SUMS"))
        .ok_or(INVALID)?;
    version(path.strip_prefix('v').ok_or(INVALID)?)?;
    Ok(path)
}

fn newer(tag: &str, current: &str) -> Result<bool> {
    let next = version(tag.strip_prefix('v').ok_or(INVALID)?)?;
    Ok(next >= [0, 21, 0] && next > version(current)?)
}

// The release job compares both local files with the uploaded GitHub
// assets before producing this standard sha256sum file. A final comment
// binds the tag and byte count. Never select a binary by a supplied path.
fn release(tag: &str, sums: &[u8]) -> Result<Release> {
    version(tag.strip_prefix('v').ok_or(INVALID)?)?;
    let data = std::str::from_utf8(sums).map_err(|_| INVALID)?;
    let mut lines = data.lines();
    let mut entry = |name: &str| {
        let (hash, file) = lines
            .next()
            .and_then(|s| s.split_once("  "))
            .ok_or(INVALID)?;
        if file != name || hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(INVALID);
        }
        Ok(hash.to_ascii_lowercase())
    };
    let digest = entry(ASSET)?;
    entry(&format!("{ASSET}.tar.gz"))?;
    let size = lines
        .next()
        .and_then(|s| s.strip_prefix(&format!("# codex-native {tag} ")))
        .filter(|s| s.bytes().all(|b| b.is_ascii_digit()) && !s.starts_with('0'))
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|s| (64..=MAX).contains(s))
        .ok_or(INVALID)?;
    if lines.next().is_some() {
        return Err(INVALID);
    }
    Ok(Release {
        tag: tag.to_owned(),
        url: format!("{DOWNLOAD}/{tag}/{ASSET}"),
        size,
        digest,
    })
}

fn asset_redirect(url: &str) -> bool {
    [
        "https://release-assets.githubusercontent.com/",
        "https://objects.githubusercontent.com/",
        "https://github-releases.githubusercontent.com/",
    ]
    .iter()
    .any(|prefix| url.starts_with(prefix))
        && url.len() <= 16384
        && url
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\')
}

enum Reply {
    Data(Vec<u8>),
    Redirect(String),
}

// Handle redirects explicitly. Signed asset locations travel through
// stdin so they aren't included in curl's process arguments.
fn request_url(url: &str, cap: u64, retry: &mut Option<u64>) -> Result<Reply> {
    let mut child = Command::new("/usr/bin/curl")
        .env_clear()
        .args([
            "-q",
            "--silent",
            "--fail",
            "--globoff",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--tlsv1.2",
            "--connect-timeout",
            "8",
            "--max-time",
            "60",
            "--max-filesize",
            &cap.to_string(),
            "--user-agent",
            concat!("codex-native/", env!("CARGO_PKG_VERSION")),
            "--write-out",
            "%{stderr}%{response_code}\\n%{redirect_url}%{onerror}\\n%header{x-ratelimit-remaining}\\n%header{x-ratelimit-reset}\\n%header{retry-after}",
            "--config",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| "Updates require /usr/bin/curl.")?;
    let ok = child
        .stdin
        .take()
        .is_some_and(|mut pipe| writeln!(pipe, "url = \"{url}\"").is_ok());
    let result = child.wait_with_output().map_err(|_| NETWORK)?;
    let meta = std::str::from_utf8(&result.stderr).map_err(|_| NETWORK)?;
    if !ok || !result.status.success() || result.stdout.len() as u64 > cap {
        if let Some(after) = rate_limit(meta, now()) {
            *retry = Some(after);
            return Err(LIMITED);
        }
        return Err(NETWORK);
    }
    match meta.split_once('\n') {
        Some(("200", "")) => Ok(Reply::Data(result.stdout)),
        Some(("301" | "302" | "303" | "307" | "308", next)) => Ok(Reply::Redirect(next.to_owned())),
        _ => Err(NETWORK),
    }
}

fn asset(url: &str, cap: u64, retry: &mut Option<u64>) -> Result<Vec<u8>> {
    match request_url(url, cap, retry)? {
        Reply::Data(bytes) => Ok(bytes),
        Reply::Redirect(next) if asset_redirect(&next) => match request_url(&next, cap, retry)? {
            Reply::Data(bytes) => Ok(bytes),
            Reply::Redirect(_) => Err(INVALID),
        },
        Reply::Redirect(_) => Err(INVALID),
    }
}

// A 403 alone can also mean access was denied. Only identify a quota
// response if the server advertises a limit or sends HTTP 429.
fn rate_limit(meta: &str, now: u64) -> Option<u64> {
    let mut fields = meta.split('\n');
    let code = fields.next()?;
    let _location = fields.next()?;
    let remaining = fields.next()?.trim();
    let reset = fields
        .next()?
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|v| *v > now);
    let delay = fields
        .next()?
        .trim()
        .parse::<u64>()
        .ok()
        .map(|n| now.saturating_add(n));
    if code != "429" && !(code == "403" && (remaining == "0" || delay.is_some())) {
        return None;
    }
    let at = reset.max(delay).unwrap_or(now.saturating_add(HOUR));
    Some(
        at.saturating_add(5)
            .clamp(now.saturating_add(60), now.saturating_add(DAY)),
    )
}

fn verify(info: &Release, bytes: &[u8]) -> Result<()> {
    if bytes.len() as u64 != info.size
        || bytes.len() < 64
        || &bytes[..7] != b"\x7fELF\x02\x01\x01"
        || !matches!(bytes[16], 2 | 3)
        || bytes[17..24] != [0, 62, 0, 1, 0, 0, 0]
        || bytes[24..32] == [0; 8]
    {
        return Err("Not a Linux x86-64 executable. Skipped update.");
    }
    let hash = glib::compute_checksum_for_data(glib::ChecksumType::Sha256, bytes);
    if hash.as_deref() != Some(info.digest.as_str()) {
        return Err("SHA-256 mismatch. No update installed.");
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Preferences {
    enabled: bool,
    last: u64,
    retry: u64,
}
fn config() -> PathBuf {
    glib::user_config_dir().join("codex-native/updates.json")
}
impl Preferences {
    fn load() -> Self {
        match fs::read(config()) {
            Ok(raw) => {
                let data = serde_json::from_slice::<Value>(&raw).unwrap_or_default();
                Self {
                    enabled: data["automatic"].as_bool().unwrap_or(false),
                    last: data["checked"].as_u64().unwrap_or(0),
                    retry: data["retryAfter"].as_u64().unwrap_or(0),
                }
            }
            Err(e) => Self {
                enabled: e.kind() == std::io::ErrorKind::NotFound,
                last: 0,
                retry: 0,
            },
        }
    }
    fn save(self) -> Result<()> {
        let path = config();
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path.parent().ok_or(PREFS)?)
            .map_err(|_| PREFS)?;
        let bytes = json!({"automatic":self.enabled,"checked":self.last,"retryAfter":self.retry})
            .to_string();
        glib::file_set_contents_full(
            path,
            bytes.as_bytes(),
            glib::FileSetContentsFlags::CONSISTENT,
            0o600,
        )
        .map_err(|_| PREFS)
    }
    fn due(self, now: u64) -> bool {
        if !self.enabled {
            return false;
        }
        if self.retry > 0 && self.retry.saturating_sub(now) <= DAY {
            return now >= self.retry;
        }
        now < self.last || now.saturating_sub(self.last) >= DAY
    }
    fn record(&mut self, now: u64, success: bool, retry: Option<u64>) {
        if success {
            self.last = now;
            self.retry = 0;
        } else {
            self.retry = retry.unwrap_or(now.saturating_add(HOUR));
        }
    }
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn replace(
    path: &Path,
    info: &Release,
    bytes: &[u8],
    still_valid: impl FnOnce() -> bool,
) -> Result<()> {
    verify(info, bytes)?;
    let dir = path.parent().ok_or(INSTALL)?;
    let stage = dir.join(format!(".codex-native-{}", glib::uuid_string_random()));
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&stage)
        .map_err(|_| INSTALL)?;
    let result = (|| {
        out.write_all(bytes).map_err(|_| INSTALL)?;
        out.set_permissions(fs::Permissions::from_mode(0o755))
            .map_err(|_| INSTALL)?;
        out.sync_all().map_err(|_| INSTALL)?;
        drop(out);
        if !still_valid() {
            return Err("Install location or settings changed. Skipped update.");
        }
        fs::rename(&stage, path).map_err(|_| INSTALL)?;
        let _ = File::open(dir).and_then(|d| d.sync_all());
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(stage);
    }
    result
}

fn check(manual: bool) -> Result<String> {
    if !installed() {
        return Err("Updates require the local installation.");
    }
    // Prevent two application instances from racing to replace one another.
    let path = target();
    let lock = File::open(&path).map_err(|_| INSTALL)?;
    let _lock =
        crate::file_lock::FileLock::acquire(lock).map_err(|_| "Another update is in progress.")?;
    if !installed() {
        return Err("Restart to load the updated version.");
    }
    let prefs = Preferences::load();
    if !manual && !prefs.due(now()) {
        return Ok("Daily updates enabled.".to_owned());
    }
    let mut retry = None;
    let result = fetch_update(&path, manual, &mut retry);
    // Another window may have disabled checks during the download.
    let mut latest = Preferences::load();
    latest.record(now(), result.is_ok(), retry);
    let saved = latest.save();
    match (result, saved) {
        (Ok(s), Err(_)) => Ok(format!("{s} Could not save the check time.")),
        (result, _) => result,
    }
}

fn fetch_update(path: &Path, manual: bool, retry: &mut Option<u64>) -> Result<String> {
    let Reply::Redirect(location) = request_url(LATEST, 16 * 1024, retry)? else {
        return Err(INVALID);
    };
    let tag = latest_tag(&location)?;
    if !newer(tag, VERSION)? {
        return Ok("Already up to date.".to_owned());
    }
    let sums = asset(&format!("{DOWNLOAD}/{tag}/SHA256SUMS"), 4096, retry)?;
    let info = release(tag, &sums)?;
    let bytes = asset(&info.url, info.size, retry)?;
    replace(path, &info, &bytes, || {
        installed() && (manual || Preferences::load().enabled)
    })?;
    Ok(format!(
        "{} installed. Reopen Codex Native to use it.",
        info.tag
    ))
}

#[derive(Default)]
struct Status {
    busy: bool,
    text: String,
    status: glib::WeakRef<gtk::Label>,
    button: glib::WeakRef<gtk::Button>,
    toggle: glib::WeakRef<gtk::CheckButton>,
}
thread_local! {static STATE:RefCell<Status>=RefCell::default();}
fn report(text: &str, busy: bool) {
    STATE.with_borrow_mut(|s| {
        s.busy = busy;
        s.text = text.into();
        if let Some(label) = s.status.upgrade() {
            label.set_text(text);
        }
        if let Some(button) = s.button.upgrade() {
            button.set_sensitive(!busy && installed());
        }
        if let Some(toggle) = s.toggle.upgrade() {
            toggle.set_sensitive(!busy);
        }
    });
}

fn request(manual: bool) {
    if !installed() || STATE.with_borrow(|s| s.busy) || (!manual && !Preferences::load().due(now()))
    {
        return;
    }
    report("Checking GitHub…", true);
    glib::MainContext::default().spawn_local(async move {
        let result = gio::spawn_blocking(move || check(manual))
            .await
            .unwrap_or(Err("Update check failed."));
        match result {
            Ok(message) => report(&message, false),
            Err(error) => {
                let prefs = Preferences::load();
                if prefs.enabled
                    && prefs.retry > now()
                    && let Ok(time) = glib::DateTime::from_unix_local(prefs.retry as i64)
                    && let Ok(text) = time.format("%H:%M")
                {
                    report(&format!("{error} Retry after {text}."), false);
                } else {
                    report(error, false);
                }
            }
        }
    });
}

pub fn start(window: &gtk::ApplicationWindow) {
    if !installed() {
        return;
    }
    let weak = window.downgrade();
    glib::timeout_add_local_once(Duration::from_secs(8), move || {
        if weak.upgrade().is_some() {
            request(false);
        }
    });
    let weak = window.downgrade();
    // Only re-read local preferences on this tick. Network access still
    // waits for a full day after a successful check or the retry time.
    glib::timeout_add_local(Duration::from_secs(300), move || {
        if weak.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        request(false);
        glib::ControlFlow::Continue
    });
}

pub fn controls() -> gtk::Box {
    let body = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let caption = gtk::Label::new(None);
    caption.set_xalign(0.);
    caption.add_css_class("minor");
    caption.set_wrap(true);
    caption.set_max_width_chars(55);
    if !installed() {
        let message = STATE.with_borrow(|s| s.text.clone());
        caption.set_text(&if message.is_empty() {
            format!("v{VERSION} · Automatic updates require the local installation.")
        } else {
            message
        });
        body.append(&caption);
        return body;
    }
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let toggle = gtk::CheckButton::with_label(&format!("Daily updates · v{VERSION}"));
    toggle.set_active(Preferences::load().enabled);
    toggle.set_hexpand(true);
    toggle.set_tooltip_text(Some(
        "Check and install stable GitHub releases daily. Changes are saved immediately.",
    ));
    let check = gtk::Button::with_label("Check and install");
    check.connect_clicked(|_| request(true));
    toggle.connect_toggled(|btn| {
        let mut prefs = Preferences::load();
        prefs.enabled = btn.is_active();
        if let Err(e) = prefs.save() {
            if btn.is_active() != Preferences::load().enabled {
                btn.set_active(!btn.is_active());
            }
            report(e, false);
        } else {
            report(
                if prefs.enabled {
                    "Daily updates enabled."
                } else {
                    "Automatic updates off."
                },
                false,
            );
        }
    });
    STATE.with_borrow_mut(|s| {
        s.status = caption.downgrade();
        s.button = check.downgrade();
        s.toggle = toggle.downgrade();
        check.set_sensitive(!s.busy);
        toggle.set_sensitive(!s.busy);
        caption.set_text(if s.text.is_empty() {
            "Verified updates apply on next launch."
        } else {
            &s.text
        });
    });
    row.append(&toggle);
    row.append(&check);
    body.append(&row);
    body.append(&caption);
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sums() -> String {
        format!(
            "{}  {ASSET}\n{}  {ASSET}.tar.gz\n# codex-native v0.21.1 128\n",
            "0".repeat(64),
            "1".repeat(64)
        )
    }
    #[test]
    fn only_newer_stable_versions() {
        assert!(!newer("v0.21.0", "0.21.0").unwrap());
        assert!(!newer("v0.21.9", "0.21.10").unwrap());
        assert!(newer("v0.21.10", "0.21.9").unwrap());
        assert!(!newer("v0.20.0", "0.19.0").unwrap());
        for v in [
            "0.21.0",
            "v0.21.1-beta",
            "v0.021.1",
            "v1.2",
            "v+1.3.9",
            "v1.3.5/../a",
        ] {
            assert!(latest_tag(&format!("{DOWNLOAD}/{v}/SHA256SUMS")).is_err());
        }
    }

    #[test]
    fn tag_must_come_from_our_latest_checksums_redirect() {
        let ok = format!("{DOWNLOAD}/v0.21.1/SHA256SUMS");
        assert_eq!(latest_tag(&ok), Ok("v0.21.1"));
        for bad in [
            ok.replace("github.com", "github.com.example"),
            ok.replace("https:", "http:"),
            ok.replace("/aridlin/", "/another/"),
            ok.replace("/v0.", "//v0."),
            ok.replace("SHA256SUMS", ASSET),
            format!("{ok}?source=other"),
            format!("{ok}\n"),
        ] {
            assert!(latest_tag(&bad).is_err());
        }
    }

    #[test]
    fn require_tag_size_unique_asset_and_both_hashes() {
        let text = sums();
        let info = release("v0.21.1", text.as_bytes()).unwrap();
        assert_eq!(info.url, format!("{DOWNLOAD}/v0.21.1/{ASSET}"));
        assert_eq!(info.size, 128);
        assert_eq!(info.digest, "0".repeat(64));
        for change in [
            text.replace("v0.21.1", "v0.21.2"),
            text.replace("128", "63"),
            text.replace("128", "67108865"),
            text.replace("128", "+128"),
            text.replace("128", "0128"),
            text.replace(ASSET, "unexpected-file"),
            text.replace(".tar.gz", ""),
            text.replace("  ", " "),
            text.replace(&"1".repeat(64), &"1".repeat(63)),
            text.replace(&"0".repeat(64), &"z".repeat(64)),
            text.lines().take(2).collect::<Vec<_>>().join("\n"),
            format!("{text}{text}"),
        ] {
            assert!(release("v0.21.1", change.as_bytes()).is_err());
        }
    }
    #[test]
    fn only_github_binary_storage_redirects() {
        assert!(asset_redirect(
            "https://release-assets.githubusercontent.com/a?test=true"
        ));
        for url in [
            "http://release-assets.githubusercontent.com/x",
            "https://release-assets.githubusercontent.com.fake.org/x",
            "https://release-assets.githubusercontent.com@fake.org/x",
            "https://objects.githubusercontent.com/a\n--insecure",
        ] {
            assert!(!asset_redirect(url));
        }
    }
    #[test]
    fn check_bytes_before_replacing() {
        let mut bytes = vec![0; 128];
        bytes[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        bytes[16] = 3;
        bytes[18] = 62;
        bytes[20] = 1;
        bytes[26] = 1;
        let mut info = release("v0.21.1", sums().as_bytes()).unwrap();
        info.digest = glib::compute_checksum_for_data(glib::ChecksumType::Sha256, &bytes)
            .unwrap()
            .to_string();
        let dir = std::env::temp_dir().join(glib::uuid_string_random().as_str());
        fs::create_dir(&dir).unwrap();
        let path = dir.join("fixture");
        fs::write(&path, "old").unwrap();
        bytes[90] = 1;
        assert!(replace(&path, &info, &bytes, || true).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old");
        bytes[90] = 0;
        assert!(replace(&path, &info, &bytes, || false).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old");
        replace(&path, &info, &bytes, || true).unwrap();
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o755);
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn respect_rate_limits_without_treating_every_403_as_a_quota() {
        assert_eq!(rate_limit("403\n\n0\n12500\n", 10000), Some(12505));
        assert_eq!(rate_limit("429\n\n0\n12500\n3600", 10000), Some(13605));
        assert_eq!(rate_limit("429\n\n\n\n", 10000), Some(13605));
        assert_eq!(rate_limit("403\n\n20\n12500\n", 10000), None);
        assert_eq!(rate_limit("502\n\n0\n12500\n", 10000), None);
    }
    #[test]
    fn a_failed_download_leaves_the_previous_success_intact() {
        let mut prefs = Preferences {
            enabled: true,
            last: 1,
            retry: 0,
        };
        prefs.record(DAY + 1, false, None);
        assert_eq!(prefs.last, 1);
        assert!(!prefs.due(DAY + HOUR));
        assert!(prefs.due(DAY + HOUR + 1));
        prefs.record(DAY + HOUR + 1, false, Some(DAY + HOUR + 71));
        assert!(!prefs.due(DAY + HOUR + 70));
        assert!(prefs.due(DAY + HOUR + 71));
        prefs.enabled = false;
        assert!(!prefs.due(3 * DAY));
        prefs.record(3 * DAY, true, None);
        prefs.enabled = true;
        assert_eq!(prefs.retry, 0);
        assert!(!prefs.due(4 * DAY - 1));
        assert!(prefs.due(4 * DAY));
    }
    #[test]
    fn daily_and_disabled() {
        let on = Preferences {
            last: 1,
            retry: 0,
            enabled: true,
        };
        assert!(!on.due(DAY));
        assert!(on.due(DAY + 1));
        assert!(
            !Preferences {
                last: 0,
                retry: 0,
                enabled: false
            }
            .due(DAY + 1)
        );
    }
}
