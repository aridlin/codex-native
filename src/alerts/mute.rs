//! Desktop banner exceptions belong to the shared window router. Neither
//! server receipts nor Activity consult this preference.
use super::Router;
use crate::{inbox, remote};
use gtk::glib;
use serde_json::Value;
use std::{
    collections::HashSet,
    fs, io,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::PathBuf,
};

#[derive(Default)]
pub(super) struct Mutes {
    directory: Option<PathBuf>,
    session: HashSet<String>,
    saved: HashSet<String>,
}

fn key(web: bool, id: &str) -> String {
    let source = if web { "chatgpt" } else { "codex" };
    glib::compute_checksum_for_data(
        glib::ChecksumType::Sha256,
        format!("{source}:{id}").as_bytes(),
    )
    .expect("GLib supports SHA256")
    .into()
}

impl Mutes {
    fn bind(&mut self, root: PathBuf, account: &Value) {
        let directory = remote::account_key(account).map(|name| root.join(name));
        if self.directory.is_some() && self.directory != directory {
            self.session.clear();
        }
        self.directory = directory;
        self.saved.clear();
        if let Some(path) = &self.directory
            && let Ok(entries) = fs::read_dir(path)
        {
            // The sidebar consults the cache only. One scan per account
            // refresh avoids opening a file for every row on every render.
            self.saved.extend(entries.flatten().filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                (name.len() == 64
                    && name.bytes().all(|c| c.is_ascii_hexdigit())
                    && entry.file_type().is_ok_and(|ty| ty.is_file()))
                .then_some(name)
            }));
        }
    }

    pub(super) fn contains(&self, web: bool, id: &str) -> bool {
        if self.session.is_empty() && self.saved.is_empty() {
            return false;
        }
        let name = key(web, id);
        self.session.contains(&name) || self.saved.contains(&name)
    }

    // Independent app windows may update the same account. Verify this
    // one marker again just before dispatching a desktop notification.
    pub(super) fn check(&mut self, web: bool, id: &str) -> bool {
        let Some(dir) = &self.directory else {
            return self.contains(web, id);
        };
        let name = key(web, id);
        match dir.join(&name).symlink_metadata() {
            Ok(meta) if meta.is_file() => {
                self.saved.insert(name);
                true
            }
            Err(err) if err.kind() != io::ErrorKind::NotFound => self.contains(web, id),
            _ => {
                self.saved.remove(&name);
                self.session.contains(&name)
            }
        }
    }

    fn set(&mut self, web: bool, id: &str, mute: bool) -> io::Result<bool> {
        if !inbox::valid_id(id) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let name = key(web, id);
        let Some(directory) = &self.directory else {
            if mute {
                self.session.insert(name);
            } else {
                self.session.remove(&name);
            }
            return Ok(false);
        };

        // One empty owner-only file per muted thread, so changing one row
        // never overwrites unrelated changes from another window.
        let path = directory.join(&name);
        if mute {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(directory)?;
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(_) => {}
                Err(err)
                    if err.kind() == io::ErrorKind::AlreadyExists
                        && path.symlink_metadata()?.is_file() => {}
                Err(err) => return Err(err),
            }
            self.saved.insert(name);
        } else {
            if let Err(err) = fs::remove_file(path)
                && err.kind() != io::ErrorKind::NotFound
            {
                return Err(err);
            }
            self.session.remove(&name);
            self.saved.remove(&name);
        }
        Ok(true)
    }
}

impl Router {
    pub fn account(&self, account: &Value) {
        let root = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| glib::home_dir().join(".local/state"))
            .join("codex-native/muted");
        self.0.borrow_mut().mutes.bind(root, account);
    }

    pub fn muted(&self, web: bool, id: &str) -> bool {
        self.0.borrow().mutes.contains(web, id)
    }

    pub fn set_mute(&self, web: bool, id: &str, mute: bool) -> io::Result<bool> {
        let mut routes = self.0.borrow_mut();
        let saved = routes.mutes.set(web, id, mute)?;
        if mute
            && let Some(banner) = &routes.banner
            && let Some((source, chat)) = routes.history.target(banner.serial)
            && source == web
            && chat == id
        {
            routes.banner = None;
        }
        Ok(saved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;

    fn identity(user: &str, workspace: &str) -> Value {
        json!({"account":{"type":"chatgpt"},"userId":user,"workspaceRouting":{"chatgptAccountId":workspace}})
    }

    #[test]
    fn private_and_distinct_across_users_workspaces_and_products() {
        let root = std::env::temp_dir().join(glib::uuid_string_random().as_str());
        let chat = "synthetic-chat";
        let owner = identity("synthetic-user", "synthetic-team");
        let mut a = Mutes::default();
        a.bind(root.clone(), &owner);
        assert!(a.set(false, chat, true).unwrap());
        assert!(!a.contains(true, chat));
        let path = a.directory.as_ref().unwrap().join(key(false, chat));
        assert!(!path.to_string_lossy().contains("synthetic"));
        let meta = path.metadata().unwrap();
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        assert_eq!(meta.len(), 0);
        let mut b = Mutes::default();
        b.bind(root.clone(), &owner);
        assert!(b.contains(false, chat));
        assert!(b.set(true, chat, true).unwrap());
        assert!(a.check(true, chat));
        a.set(false, chat, false).unwrap();
        assert!(!b.check(false, chat));
        assert!(b.contains(true, chat));
        b.bind(root.clone(), &identity("other", "synthetic-team"));
        assert!(!b.check(true, chat));
        b.bind(root.clone(), &identity("synthetic-user", "other"));
        assert!(!b.contains(true, chat));
        a.set(true, chat, false).unwrap();
        fs::remove_dir(a.directory.unwrap()).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn unknown_workspace_never_writes_or_promotes_mutes() {
        let root = std::env::temp_dir().join(glib::uuid_string_random().as_str());
        let router = Router::default();
        let other_page = router.clone();
        let bind = |account| router.0.borrow_mut().mutes.bind(root.clone(), &account);
        bind(identity("synthetic", ""));
        assert!(!router.set_mute(false, "chat", true).unwrap());
        assert!(other_page.muted(false, "chat"));
        bind(identity("synthetic", "workspace"));
        assert!(other_page.muted(false, "chat"));
        assert!(!root.exists());
        router.reset();
        assert!(!other_page.muted(false, "chat"));
        assert!(router.set_mute(false, "", true).is_err());
    }

    #[test]
    fn write_failure_does_not_change_the_displayed_state() {
        let path = std::env::temp_dir().join(glib::uuid_string_random().as_str());
        fs::File::create_new(&path).unwrap();
        let mut a = Mutes::default();
        a.bind(path.clone(), &identity("user", "workspace"));
        assert!(a.set(false, "chat", true).is_err());
        assert!(!a.contains(false, "chat"));
        fs::remove_file(path).unwrap();
    }
}
