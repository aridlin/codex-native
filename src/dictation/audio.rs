//! Offline audio only. A job owns a private directory and, at most, one
//! child process group. Its caller holds the application until cleanup.
use gtk::glib;
use serde_json::Value;
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{ErrorKind, Read},
    os::unix::{
        fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, &'static str>;
const SETUP: &str =
    "Set absolute whisper and model paths in codex-native/dictation.json under your config folder.";
const TEMP: &str =
    "Cannot create a private recording. Check free space and runtime folder permissions.";
const FILE: &str = "Choose a local audio file up to 128 MiB and two minutes long.";
const MIC: &str = "Could not record. Check your default microphone and PipeWire or ALSA access.";
const ENGINE: &str =
    "Transcription failed. Check the local Whisper installation and model compatibility.";
const CANCELLED: &str = "Cancelled.";

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Result<Self> {
        let path =
            glib::user_runtime_dir().join(format!("codex-voice-{}", glib::uuid_string_random()));
        DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|_| TEMP)?;
        Ok(Self(path))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn program(name: &str) -> Option<PathBuf> {
    glib::find_program_in_path(name).filter(|p| p.is_absolute())
}

struct Engine {
    exe: PathBuf,
    model: PathBuf,
    cpp: bool,
}
impl Engine {
    fn local() -> Result<Self> {
        let file = glib::user_config_dir().join("codex-native/dictation.json");
        let value: Value = match fs::File::open(file) {
            Ok(f) => serde_json::from_reader(f.take(16384)).map_err(|_| SETUP)?,
            Err(e) if e.kind() == ErrorKind::NotFound => serde_json::json!({}),
            Err(_) => return Err(SETUP),
        };
        let settings = value.as_object().ok_or(SETUP)?;
        let path = |key| -> Result<Option<PathBuf>> {
            settings
                .get(key)
                .map(|p| {
                    p.as_str()
                        .map(PathBuf::from)
                        .filter(|p| p.is_absolute())
                        .ok_or(SETUP)
                })
                .transpose()
        };
        let model =
            path("model")?.unwrap_or_else(|| glib::user_cache_dir().join("whisper/base.pt"));
        // Model names would trigger an automatic download in openai-whisper.
        if !model.is_absolute() || !model.is_file() {
            return Err(SETUP);
        }
        let cpp = match model.extension().and_then(|e| e.to_str()) {
            Some("pt") => false,
            Some("bin") => true,
            _ => return Err(SETUP),
        };
        let exe = path("whisper")?
            .or_else(|| program(if cpp { "whisper-cli" } else { "whisper" }))
            .ok_or(SETUP)?;
        if !exe
            .metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        {
            return Err(SETUP);
        }
        Ok(Self { exe, model, cpp })
    }

    fn command(&self, dir: &Path) -> Command {
        let mut cmd = Command::new(&self.exe);
        cmd.env_remove("PYTHONPATH")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("HF_HUB_OFFLINE", "1")
            .env("CUDA_VISIBLE_DEVICES", "")
            .env("TMPDIR", dir);
        if self.cpp {
            cmd.args([
                "-ng", "-t", "4", "-l", "auto", "-otxt", "-of", "voice", "-m",
            ])
            .arg(&self.model)
            .args(["-f", "voice.wav"]);
        } else {
            cmd.args(["voice.wav", "--model"]).arg(&self.model).args([
                "--task",
                "transcribe",
                "--device",
                "cpu",
                "--fp16",
                "False",
                "--threads",
                "4",
                "--verbose",
                "False",
                "--output_format",
                "txt",
                "--output_dir",
                ".",
            ]);
        }
        cmd
    }
}

#[derive(Default)]
pub(super) struct Job {
    pub recording: AtomicBool,
    pub stop: AtomicBool,
    pub cancel: AtomicBool,
}

impl Job {
    // No audio, text or helper diagnostics go to the application's log.
    fn process(
        &self,
        dir: &Path,
        mut cmd: Command,
        capture: bool,
        seconds: u64,
        error: &'static str,
    ) -> Result<()> {
        if self.cancel.load(Relaxed) {
            return Err(CANCELLED);
        }
        let mut child = cmd
            .current_dir(dir)
            .process_group(0)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| error)?;
        let start = Instant::now();
        let mut interrupted = None;
        self.recording.store(capture, Relaxed);
        // Only signal our own group while its leader remains unreaped.
        let group = -(child.id() as i32);
        let signal = |sig| unsafe {
            libc::kill(group, sig);
        };
        let failure = loop {
            if self.cancel.load(Relaxed) {
                break CANCELLED;
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    return if status.success() || (capture && interrupted.is_some()) {
                        Ok(())
                    } else {
                        Err(error)
                    };
                }
                Err(_) => break error,
                _ => {}
            }
            if let Some(sent) = interrupted {
                if Instant::now().duration_since(sent) > Duration::from_secs(2) {
                    break MIC;
                }
            } else if capture && (self.stop.load(Relaxed) || start.elapsed().as_secs() >= seconds) {
                signal(libc::SIGINT);
                interrupted = Some(Instant::now());
            } else if start.elapsed().as_secs() >= seconds {
                break "Audio processing timed out. Try a shorter clip.";
            }
            std::thread::sleep(Duration::from_millis(60));
        };
        signal(libc::SIGKILL);
        let _ = child.wait();
        Err(failure)
    }

    fn capture(&self, dir: &Path) -> Result<PathBuf> {
        let mut cmd = if let Some(exe) = program("pw-record") {
            let mut c = Command::new(exe);
            c.args([
                "--format=s16",
                "--rate=16000",
                "--channels=1",
                "--sample-count=1920000",
            ]);
            c
        } else {
            let mut c = Command::new(
                program("arecord")
                    .ok_or("Install pw-record or arecord, or choose an audio file.")?,
            );
            c.args([
                "-q", "-f", "S16_LE", "-r", "16000", "-c", "1", "-t", "wav", "-d", "120",
            ]);
            c
        };
        cmd.arg("capture.wav").stdin(Stdio::null());
        self.process(dir, cmd, true, 120, MIC)?;
        self.recording.store(false, Relaxed);
        let file = dir.join("capture.wav");
        if !file.metadata().is_ok_and(|m| m.len() > 3200) {
            return Err(MIC);
        }
        Ok(file)
    }

    pub fn run(&self, source: Option<PathBuf>) -> Result<String> {
        let engine = Engine::local()?;
        let ffmpeg = program("ffmpeg").ok_or("Install FFmpeg to decode audio locally.")?;
        let dir = Scratch::new()?;
        let source = match source {
            Some(path) => path,
            None => self.capture(&dir.0)?,
        };
        let input = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(source)
            .map_err(|_| FILE)?;
        if !input
            .metadata()
            .is_ok_and(|m| m.is_file() && (1..=128 * 1024 * 1024).contains(&m.len()))
        {
            return Err(FILE);
        }
        // Decode one open descriptor only. Playlists cannot fetch URLs or
        // open further files, and the engine sees just a known PCM WAV.
        let mut decode = Command::new(ffmpeg);
        decode.stdin(input).args([
            "-nostdin",
            "-protocol_whitelist",
            "fd",
            "-i",
            "fd:",
            "-map",
            "0:a:0",
            "-t",
            "121",
            "-ar",
            "16000",
            "-ac",
            "1",
            "-c:a",
            "pcm_s16le",
            "-map_metadata",
            "-1",
            "voice.wav",
        ]);
        self.process(&dir.0, decode, false, 30, FILE)?;
        let len = dir.0.join("voice.wav").metadata().map_err(|_| FILE)?.len();
        if !(3200..=120 * 32000 + 1024).contains(&len) {
            return Err(FILE);
        }
        let mut transcribe = engine.command(&dir.0);
        transcribe.stdin(Stdio::null());
        self.process(&dir.0, transcribe, false, 300, ENGINE)?;
        let mut text = String::new();
        fs::File::open(dir.0.join("voice.txt"))
            .and_then(|f| f.take(65537).read_to_string(&mut text))
            .map_err(|_| ENGINE)?;
        if text.len() > 65536 || text.contains('\0') {
            return Err(ENGINE);
        }
        let text = text.trim();
        if text.is_empty() {
            return Err("No speech detected. Try another clip.");
        }
        Ok(text.to_owned())
    }
}
