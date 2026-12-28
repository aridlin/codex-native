//! Write complete, private copies without replacing an existing entry.
use super::{Source, explorer, glib, safe};
use std::{
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawFd,
    },
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

pub(super) struct Folder(File);

fn pinned(f: &File) -> PathBuf {
    format!("/proc/self/fd/{}", f.as_raw_fd()).into()
}

impl Folder {
    // All operations use this handle, even if the destination is renamed
    // while a large video is streaming. Never follow directory symlinks.
    pub fn open(path: &Path) -> Result<Self, String> {
        let mut dir = File::open("/").map_err(|e| e.to_string())?;
        for component in path
            .strip_prefix("/")
            .map_err(|_| "Choose a local folder.")?
            .components()
        {
            let Component::Normal(name) = component else {
                return Err("Invalid folder.".into());
            };
            dir = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW)
                .open(pinned(&dir).join(name))
                .map_err(|e| format!("Choose a folder without symbolic links. {e}"))?;
        }
        Ok(Self(dir))
    }

    pub fn save(
        &self,
        source: &Source,
        name: &str,
        unique: bool,
        cancel: &AtomicBool,
    ) -> Result<String, String> {
        if !valid_name(name) {
            return Err("Invalid filename.".into());
        }
        let local = match source {
            Source::Local(path) => Some(explorer::Selection::for_path(path)?.open()?.1),
            Source::Embedded(_) => None,
        };
        self.copy(source, local, name, unique, cancel)
            .map_err(|e| e.to_string())
    }

    fn copy(
        &self,
        source: &Source,
        local: Option<File>,
        name: &str,
        unique: bool,
        cancel: &AtomicBool,
    ) -> io::Result<String> {
        let dir = pinned(&self.0);
        let temp = format!(".codex-{}.part", glib::uuid_string_random());
        let path = dir.join(&temp);
        let mut out = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)?;
        let same_temp = |out: &File| -> io::Result<bool> {
            let a = out.metadata()?;
            let b = fs::symlink_metadata(&path)?;
            Ok(a.dev() == b.dev() && a.ino() == b.ino())
        };
        let result = (|| {
            if let Some(input) = local {
                let info = input.metadata()?;
                let mut stream = (&input).take(info.len());
                transfer(&mut stream, &mut out, cancel)?;
                let after = input.metadata()?;
                if stream.limit() != 0
                    || info.len() != after.len()
                    || info.ctime() != after.ctime()
                    || info.ctime_nsec() != after.ctime_nsec()
                {
                    return Err(io::Error::other("File changed during the copy. Try again."));
                }
            } else if let Source::Embedded(bytes) = source {
                transfer(&mut &bytes[..], &mut out, cancel)?;
            }
            out.sync_all()?;
            let from = CString::new(temp)?;
            for i in 1..=10_000 {
                if cancel.load(Ordering::Relaxed) {
                    return Err(io::Error::other("Cancelled."));
                }
                if !same_temp(&out)? {
                    return Err(io::Error::other("Temporary file changed."));
                }
                let candidate = numbered(name, i);
                let to = CString::new(candidate.as_str())?;
                let fd = self.0.as_raw_fd();
                // SAFETY: fd is borrowed from the pinned live directory. Both
                // names are NUL-terminated single components alive for this call.
                let rc = unsafe {
                    libc::renameat2(fd, from.as_ptr(), fd, to.as_ptr(), libc::RENAME_NOREPLACE)
                };
                if rc == 0 {
                    return Ok(candidate);
                }
                let e = io::Error::last_os_error();
                if e.kind() != io::ErrorKind::AlreadyExists {
                    return Err(e);
                }
                if !unique {
                    return Err(io::Error::other(
                        "Choose a new name. That file already exists.",
                    ));
                }
            }
            Err(io::Error::other("Too many files with the same name."))
        })();
        if result.is_err() && same_temp(&out).unwrap_or(false) {
            let _ = fs::remove_file(path);
        }
        result
    }
}

fn transfer(input: &mut impl Read, out: &mut impl Write, cancel: &AtomicBool) -> io::Result<()> {
    let mut buffer = vec![0; 128 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(io::Error::other("Cancelled."));
        }
        let count = match input.read(&mut buffer) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if count == 0 {
            return Ok(());
        }
        out.write_all(&buffer[..count])?;
    }
}

fn valid_name(s: &str) -> bool {
    s.len() <= 255 && safe(s) && Path::new(s).file_name().is_some_and(|n| n == s)
}

fn numbered(name: &str, n: usize) -> String {
    if n == 1 {
        return name.to_owned();
    }
    let mut stem = name;
    let mut ext = "";
    if let Some((base, e)) = name.rsplit_once('.')
        && !base.is_empty()
        && e.len() <= 32
    {
        stem = base;
        ext = &name[base.len()..];
    }
    let suffix = format!(" ({n}){ext}");
    let mut keep = (255 - suffix.len()).min(stem.len());
    while !stem.is_char_boundary(keep) {
        keep -= 1;
    }
    format!("{}{}", &stem[..keep], suffix)
}

pub(super) fn save_new(source: &Source, dest: &Path) -> Result<(), String> {
    let folder = Folder::open(dest.parent().ok_or("Choose a folder.")?)?;
    let name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("Choose a UTF-8 filename.")?;
    folder
        .save(source, name, false, &AtomicBool::new(false))
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn suffixes_keep_the_extension_and_fit_a_single_component() {
        for n in [
            "",
            ".",
            "..",
            "/absolute",
            "sub/file",
            "file/",
            "\n",
            "a\u{202e}.txt",
        ] {
            assert!(!valid_name(n), "{n:?}");
        }
        assert_eq!(numbered("a.txt", 2), "a (2).txt");
        assert_eq!(numbered(".example", 3), ".example (3)");
        let large = format!("{}.pdf", "ą".repeat(125));
        let copy = numbered(&large, 300);
        assert!(copy.ends_with(" (300).pdf"));
        assert!(valid_name(&copy));
    }

    #[test]
    fn pinned_folder_rejects_symlinks_and_cancelled_writes_leave_no_parts() {
        let base = std::env::temp_dir().join(glib::uuid_string_random().as_str());
        fs::create_dir(&base).unwrap();
        let initial = base.join("selected");
        fs::create_dir(&initial).unwrap();
        let folder = Folder::open(&initial).unwrap();
        let moved = base.join("moved");
        fs::rename(&initial, &moved).unwrap();
        symlink(&base, &initial).unwrap();
        assert!(Folder::open(&initial).is_err());
        let src = Source::Embedded(b"example".as_slice().into());
        let cancel = AtomicBool::new(true);
        assert!(folder.save(&src, "a.txt", true, &cancel).is_err());
        assert_eq!(fs::read_dir(&moved).unwrap().count(), 0);
        cancel.store(false, Ordering::Relaxed);
        symlink(base.join("outside"), moved.join("a.txt")).unwrap();
        assert_eq!(
            folder.save(&src, "a.txt", true, &cancel).unwrap(),
            "a (2).txt"
        );
        assert_eq!(fs::read(moved.join("a (2).txt")).unwrap(), b"example");
        assert!(!base.join("outside").exists());
        assert!(!base.join("a (2).txt").exists());
        fs::remove_dir_all(&base).unwrap();
    }
}
