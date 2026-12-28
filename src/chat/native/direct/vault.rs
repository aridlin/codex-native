//! An opt-in grant belongs only to this app, host and issued registration.
//! Use the desktop Secret Service through libsecret. No plaintext fallback.
use super::{Error, FileLock, Registry, glib};
use native_chat::plan::Storage;
use std::{
    io::Write,
    process::{Command, Stdio},
};

pub(super) struct Vault {
    _lock: FileLock,
    host: String,
    client: String,
    slot: String,
}
const MAX_RECORD: usize = 64 * 1024;
impl Vault {
    pub(super) fn acquire(host: &str, client: &str, saved: Option<&str>) -> Result<Self, Error> {
        let id = super::digest(&format!("{host}\0{client}"))?;
        let root = glib::user_config_dir()
            .join("codex-native/chat-plan/locks")
            .join(id);
        let lock = FileLock::private_parent(&root.join("session")).map_err(|_| Error::Busy)?;
        Registry::edit(|r| {
            let binding = r
                .accounts
                .iter()
                .find(|a| a.client == client)
                .ok_or(Error::Login)?;
            if r.host != host || binding.slot.as_deref() != saved || binding.subject.is_none() {
                return Err(Error::Busy);
            }
            Ok(())
        })?;
        let slot = saved
            .map(str::to_owned)
            .unwrap_or_else(|| glib::uuid_string_random().to_string());
        if !glib::uuid_string_is_valid(&slot) {
            return Err(Error::Keyring);
        }
        Ok(Self {
            _lock: lock,
            host: host.to_owned(),
            client: client.to_owned(),
            slot,
        })
    }
    fn run(&self, action: &str, record: Option<&str>) -> Result<String, Error> {
        if record.is_some_and(|s| s.is_empty() || s.len() > MAX_RECORD) {
            return Err(Error::Keyring);
        }
        let mut command = Command::new("/usr/bin/timeout");
        command.args(["-k", "2", "25", "/usr/bin/secret-tool", action]);
        if record.is_some() {
            command.arg("--label=Codex Native · ChatGPT plan");
        }
        // Do not inherit debug logging or unrelated API credentials.
        command
            .env_clear()
            .env("PATH", "/usr/bin")
            .env("LANG", "C.UTF-8");
        for key in [
            "HOME",
            "DBUS_SESSION_BUS_ADDRESS",
            "XDG_RUNTIME_DIR",
            "XDG_DATA_HOME",
            "XDG_CONFIG_HOME",
            "DISPLAY",
            "XAUTHORITY",
            "WAYLAND_DISPLAY",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let mut child = command
            .args([
                "application",
                "io.github.aridlin.CodexNative",
                "purpose",
                "chat-plan-v1",
                "host",
                &self.host,
                "slot",
                &self.slot,
            ])
            .stdin(if record.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(if action == "lookup" {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Error::Keyring)?;
        let written = record.is_none_or(|s| {
            child
                .stdin
                .take()
                .is_some_and(|mut pipe| pipe.write_all(s.as_bytes()).is_ok())
        });
        let result = child.wait_with_output().map_err(|_| Error::Keyring)?;
        if !written || !result.status.success() || result.stdout.len() > MAX_RECORD {
            return Err(Error::Keyring);
        }
        String::from_utf8(result.stdout).map_err(|_| Error::Keyring)
    }
    fn mark(&self, enabled: bool) -> Result<(), Error> {
        Registry::edit(|r| {
            let a = r
                .accounts
                .iter_mut()
                .find(|a| a.client == self.client)
                .ok_or(Error::Login)?;
            if r.host != self.host || a.slot.as_ref().is_some_and(|s| s != &self.slot) {
                return Err(Error::Busy);
            }
            a.slot = enabled.then(|| self.slot.clone());
            Ok(())
        })
    }
    pub(super) fn unlink(&self) -> Result<(), Error> {
        self.mark(false)
    }
}
impl Storage for Vault {
    fn load(&self) -> Result<String, Error> {
        self.run("lookup", None)
    }
    fn save(&self, record: &str) -> Result<(), Error> {
        self.run("store", Some(record))?;
        if self.mark(true).is_err() {
            let _ = self.run("clear", None);
            return Err(Error::Keyring);
        }
        Ok(())
    }
    fn clear(&self) -> Result<(), Error> {
        let cleared = self.run("clear", None);
        self.unlink()?;
        cleared.map(drop)
    }
}
