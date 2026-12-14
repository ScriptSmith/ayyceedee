//! What can be done with a session besides going to one of its directories: resuming it in
//! its agent, reading its conversation, and copying any of these.

use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};

use crate::messages;
use crate::session::Session;
use crate::util;

/// Runs the agent on the session, in the directory it ran in, and waits for it. Returns its
/// exit status and the directory, for the shell to go to when it is done.
pub fn resume(s: &Session) -> Result<(i32, Option<PathBuf>), String> {
    let cmd = s.resume_command().ok_or_else(|| format!("ayyceedee can't resume {} sessions", s.agent.product()))?;
    let dir = match &s.cwd {
        Some(dir) if dir.is_dir() => Some(dir.clone()),
        Some(dir) => {
            return Err(format!(
                "{} no longer exists; it was where {} session {} ran",
                util::tilde(dir),
                s.agent.product(),
                s.id
            ));
        }
        None => None,
    };
    let mut command = Command::new(&cmd[0]);
    command.args(&cmd[1..]).env_remove(crate::CD_FILE);
    let place = match &dir {
        Some(dir) => {
            command.current_dir(dir);
            format!(" in {}", util::tilde(dir))
        }
        None => String::new(),
    };
    eprintln!("acd: {}{place}", cmd.join(" "));
    let _waiting = PassInterrupts::start();
    let status = command.status().map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => format!("{} is not installed, or not on your PATH", cmd[0]),
        _ => format!("could not run {}: {e}", cmd[0]),
    })?;
    Ok((code(status), dir))
}

/// Shows the session's conversation in the pager, or prints it when output isn't a terminal.
pub fn read(s: &Session) -> Result<i32, String> {
    let terminal = io::stdout().is_terminal();
    let width =
        terminal.then(|| ratatui::crossterm::terminal::size().ok()).flatten().map(|(w, _)| (w as usize).clamp(20, 100));
    let color = terminal && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
    let out = conversation(s, width, color)?;
    if terminal && let Some(code) = page(&out) {
        return Ok(code);
    }
    let _ = io::stdout().lock().write_all(out.as_bytes());
    Ok(0)
}

/// The session's title and what was said in it, wrapped to `width` if given.
pub fn conversation(s: &Session, width: Option<usize>, color: bool) -> Result<String, String> {
    let said = messages::read(s);
    if said.is_empty() {
        return Err(format!("found no messages in {} session {}", s.agent.product(), s.id));
    }
    let bold = |text: &str| if color { format!("\x1b[1m{text}\x1b[0m") } else { text.to_string() };
    let dim = |text: &str| if color { format!("\x1b[2m{text}\x1b[0m") } else { text.to_string() };

    let mut out = String::new();
    let title = if s.title.is_empty() { "(untitled)" } else { &s.title };
    out.push_str(&format!("{}\n", bold(title)));
    let place = s.cwd.as_deref().map(|c| format!(", in {}", util::tilde(c))).unwrap_or_default();
    out.push_str(&dim(&format!("{} session {}{place}", s.agent.product(), s.id)));
    out.push_str("\n\n");
    for m in &said {
        let who = if m.user { "you".to_string() } else { s.agent.name().to_string() };
        let text = match width {
            Some(width) => wrap(m.text.trim_end(), width),
            None => m.text.trim_end().to_string(),
        };
        out.push_str(&format!("{}\n{text}\n\n", bold(&who)));
    }
    Ok(out)
}

/// `words` as one command for a POSIX shell, quoted where they need it.
pub fn shell_words(words: &[String]) -> String {
    let quote = |w: &String| {
        let plain = !w.is_empty() && w.chars().all(|c| c.is_ascii_alphanumeric() || "_-+=.,/:@%".contains(c));
        if plain { w.clone() } else { format!("'{}'", w.replace('\'', r"'\''")) }
    };
    words.iter().map(quote).collect::<Vec<_>>().join(" ")
}

/// Puts `text` on the clipboard, with the platform's program for it, or failing that, by
/// asking the terminal to (OSC 52), which works over ssh.
pub fn copy(text: &str) -> Result<(), String> {
    let wsl = std::env::var_os("WSL_DISTRO_NAME").is_some();
    let set = |var: &str| std::env::var_os(var).is_some_and(|v| !v.is_empty());
    let programs: &[&[&str]] = if cfg!(target_os = "macos") {
        &[&["pbcopy"]]
    } else if cfg!(windows) || wsl {
        &[&["clip.exe"]]
    } else if set("WAYLAND_DISPLAY") {
        &[&["wl-copy"], &["xclip", "-selection", "clipboard"], &["xsel", "--clipboard", "--input"]]
    } else if set("DISPLAY") {
        &[&["xclip", "-selection", "clipboard"], &["xsel", "--clipboard", "--input"]]
    } else {
        &[]
    };
    for program in programs {
        if !util::on_path(program[0]) {
            continue;
        }
        // clip.exe takes text other than ASCII as UTF-16, marked as such.
        let bytes = if program[0] == "clip.exe" {
            let mut b = vec![0xff, 0xfe];
            b.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            b
        } else {
            text.as_bytes().to_vec()
        };
        // Some of these stay running to hold the text: they mustn't keep the shell waiting
        // on acd's output.
        let child = Command::new(program[0])
            .args(&program[1..])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = child {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(&bytes);
            }
            if child.wait().is_ok_and(|s| s.success()) {
                return Ok(());
            }
        }
    }
    let sequence = format!("\x1b]52;c;{}\x07", base64(text.as_bytes()));
    let mut tty = terminal_out().map_err(|_| "found no clipboard to copy to".to_string())?;
    tty.write_all(sequence.as_bytes()).and_then(|_| tty.flush()).map_err(|e| format!("could not copy: {e}"))
}

fn terminal_out() -> io::Result<Box<dyn Write>> {
    #[cfg(unix)]
    if let Ok(tty) = std::fs::OpenOptions::new().write(true).open("/dev/tty") {
        return Ok(Box::new(tty));
    }
    if io::stderr().is_terminal() {
        return Ok(Box::new(io::stderr()));
    }
    Err(io::Error::other("no terminal"))
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(DIGITS[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// `text` with its lines broken between words to fit `width` characters.
pub fn wrap(text: &str, width: usize) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / width);
    for (n, line) in text.lines().enumerate() {
        if n > 0 {
            out.push('\n');
        }
        let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
        let mut used = 0;
        for word in line.split_whitespace() {
            let len = word.chars().count();
            if used == 0 {
                out.push_str(&indent);
                used = indent.chars().count();
            } else if used + 1 + len > width {
                out.push('\n');
                out.push_str(&indent);
                used = indent.chars().count();
            } else {
                out.push(' ');
                used += 1;
            }
            out.push_str(word);
            used += len;
        }
    }
    out
}

/// Opens `path` in $VISUAL or $EDITOR, or else vi, or Notepad on Windows.
pub fn edit(path: &std::path::Path) -> Result<i32, String> {
    let editor = ["VISUAL", "EDITOR"].iter().find_map(|v| std::env::var(v).ok().filter(|e| !e.trim().is_empty()));
    let fallback = if cfg!(windows) { "notepad" } else { "vi" };
    let name = editor.clone().unwrap_or_else(|| fallback.to_string());
    let mut command = match &editor {
        // As a shell would run it, since it may have options of its own.
        #[cfg(unix)]
        Some(editor) => {
            let mut c = Command::new("sh");
            c.arg("-c").arg(format!("{editor} \"$1\"")).arg("sh").arg(path);
            c
        }
        #[cfg(not(unix))]
        Some(editor) => {
            let mut words = editor.split_whitespace();
            let mut c = Command::new(words.next().unwrap_or(fallback));
            c.args(words).arg(path);
            c
        }
        None => {
            let mut c = Command::new(fallback);
            c.arg(path);
            c
        }
    };
    let _waiting = PassInterrupts::start();
    let status = command
        .env_remove(crate::CD_FILE)
        .status()
        .map_err(|e| format!("could not run {name}: {e}; set $EDITOR to the editor you use"))?;
    Ok(code(status))
}

/// Sends `text` through $PAGER, or less. None if there is no pager to run.
fn page(text: &str) -> Option<i32> {
    let pager = std::env::var("PAGER").ok().filter(|p| !p.trim().is_empty());
    let mut command = match &pager {
        #[cfg(unix)]
        Some(pager) => {
            let mut c = Command::new("sh");
            c.arg("-c").arg(pager);
            c
        }
        #[cfg(not(unix))]
        Some(pager) => {
            let mut words = pager.split_whitespace();
            let mut c = Command::new(words.next()?);
            c.args(words);
            c
        }
        None => Command::new("less"),
    };
    if std::env::var_os("LESS").is_none() {
        command.env("LESS", "FRX");
    }
    let _waiting = PassInterrupts::start();
    let mut child = command.stdin(Stdio::piped()).env_remove(crate::CD_FILE).spawn().ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        // The pager may be quit before it has read everything.
        let _ = stdin.write_all(text.as_bytes());
    }
    child.wait().ok().map(code)
}

fn code(status: ExitStatus) -> i32 {
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return 128 + signal;
    }
    status.code().unwrap_or(1)
}

/// While acd waits for a program it ran in the terminal, ctrl-c and ctrl-\ are for that program:
/// acd carries on waiting, as a shell does. The program starts with the usual handling, since
/// a handler, unlike ignoring a signal, doesn't pass on to the programs a process runs.
struct PassInterrupts {
    #[cfg(unix)]
    old: [libc::sigaction; 2],
}

#[cfg(unix)]
extern "C" fn carry_on(_: libc::c_int) {}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetConsoleCtrlHandler(handler: Option<unsafe extern "system" fn(u32) -> i32>, add: i32) -> i32;
}

#[cfg(windows)]
unsafe extern "system" fn carry_on(_: u32) -> i32 {
    1
}

impl PassInterrupts {
    fn start() -> PassInterrupts {
        #[cfg(unix)]
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = carry_on as extern "C" fn(libc::c_int) as libc::sighandler_t;
            libc::sigemptyset(&mut action.sa_mask);
            let mut old: [libc::sigaction; 2] = std::mem::zeroed();
            libc::sigaction(libc::SIGINT, &action, &mut old[0]);
            libc::sigaction(libc::SIGQUIT, &action, &mut old[1]);
            PassInterrupts { old }
        }
        #[cfg(not(unix))]
        {
            #[cfg(windows)]
            unsafe {
                SetConsoleCtrlHandler(Some(carry_on), 1);
            }
            PassInterrupts {}
        }
    }
}

impl Drop for PassInterrupts {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::sigaction(libc::SIGINT, &self.old[0], std::ptr::null_mut());
            libc::sigaction(libc::SIGQUIT, &self.old[1], std::ptr::null_mut());
        }
        #[cfg(windows)]
        unsafe {
            SetConsoleCtrlHandler(Some(carry_on), 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps() {
        assert_eq!(wrap("one two three four", 9), "one two\nthree\nfour");
        assert_eq!(wrap("  - indented item here", 12), "  - indented\n  item here");
        assert_eq!(wrap("a\n\nb", 10), "a\n\nb");
    }

    #[test]
    fn quotes() {
        let words = |w: &[&str]| w.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        assert_eq!(shell_words(&words(&["claude", "--resume", "ab-12"])), "claude --resume ab-12");
        assert_eq!(shell_words(&words(&["cd", "/a b/it's"])), r"cd '/a b/it'\''s'");
        assert_eq!(shell_words(&words(&[""])), "''");
    }

    #[test]
    fn encodes() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64("héllo wörld".as_bytes()), "aMOpbGxvIHfDtnJsZA==");
    }
}
