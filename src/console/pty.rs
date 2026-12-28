//! Runs as the *child* of command/exec, inheriting its PTY and sandbox.
//! The app server can resize its device without delivering SIGWINCH to
//! util-linux script. Relay geometry changes to that one child only.
use std::{
    io::{self, IsTerminal},
    process::Command,
    thread,
    time::Duration,
};

fn size() -> io::Result<(u16, u16)> {
    let mut ws = libc::winsize {
        ws_row: 0,
        ws_col: 0,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // Linux TIOCGWINSZ writes a single winsize into the supplied buffer.
    if unsafe { libc::ioctl(libc::STDIN_FILENO, libc::TIOCGWINSZ, &mut ws) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((ws.ws_col, ws.ws_row))
}

pub fn run() -> io::Result<u8> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other("Workspace terminal needs a PTY"));
    }
    let mut current = size()?;
    // The launcher is fixed. No filenames or user text are interpolated.
    let mut child = Command::new("/usr/bin/script")
        .args([
            "--quiet",
            "--return",
            "--flush",
            "--command",
            "export PS1='codex> '; exec /bin/bash --noprofile --norc -i",
            "/dev/null",
        ])
        .env("SHELL", "/bin/bash")
        .spawn()?;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status.code().unwrap_or(1) as u8);
        }
        let Ok(next) = size() else {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(1);
        };
        if current != next {
            current = next;
            // A live, unreaped direct child cannot have its PID reused.
            unsafe {
                libc::kill(child.id() as libc::pid_t, libc::SIGWINCH);
            }
        }
        thread::sleep(Duration::from_millis(180));
    }
}
