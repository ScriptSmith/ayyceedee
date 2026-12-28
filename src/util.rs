use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use jiff::Timestamp;

pub fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

/// The directory an environment variable names, when it is set and not empty.
pub fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// $XDG_DATA_HOME, or ~/.local/share, which the agents that follow XDG use on every system.
pub fn xdg_data() -> PathBuf {
    env_dir("XDG_DATA_HOME").unwrap_or_else(|| home().join(".local/share"))
}

/// A path with the home directory written as ~.
pub fn tilde(path: &Path) -> String {
    let home = home();
    match path.strip_prefix(&home) {
        _ if home.parent().is_none() => path.display().to_string(),
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// A path as Claude Code and Qwen Code name a project's directory after it: with a dash for
/// each UTF-16 code unit that isn't an ASCII letter or digit.
pub fn dashed(path: &Path) -> String {
    let mut out = String::new();
    for c in path.to_string_lossy().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else {
            out.extend(std::iter::repeat_n('-', c.len_utf16()));
        }
    }
    out
}

/// The top of the git repository `dir` is in, or for a linked worktree, of its main checkout.
pub fn repository(dir: &Path) -> Option<PathBuf> {
    let top = dir.ancestors().find(|d| d.join(".git").exists())?;
    let git = top.join(".git");
    // A worktree's .git is a file that names its own directory in the repository's .git, where
    // commondir leads to that .git. A submodule's has no commondir.
    let own = std::fs::read_to_string(&git).ok();
    let own = own.as_deref().and_then(|t| t.strip_prefix("gitdir:")).map(|to| resolve(top, to.trim()));
    let common = own.and_then(|own| Some(resolve(&own, std::fs::read_to_string(own.join("commondir")).ok()?.trim())));
    match common {
        Some(common) if common.ends_with(".git") => common.parent().map(Path::to_path_buf),
        _ => Some(top.to_path_buf()),
    }
}

/// `path` from `base`, with its `..`s taken out.
fn resolve(base: &Path, path: &str) -> PathBuf {
    let mut out = base.to_path_buf();
    for part in Path::new(path).components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            part => out.push(part),
        }
    }
    out
}

/// Text on one line, with runs of whitespace made one space.
pub fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, &c)| match i {
            8 | 13 | 18 | 23 => c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

pub fn mtime(path: &Path) -> Option<Timestamp> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(system_time)
}

pub fn system_time(t: SystemTime) -> Option<Timestamp> {
    Timestamp::try_from(t).ok()
}

pub fn millis(ms: i64) -> Option<Timestamp> {
    Timestamp::from_millisecond(ms).ok()
}

pub fn seconds(s: i64) -> Option<Timestamp> {
    Timestamp::from_second(s).ok()
}

/// Seconds or milliseconds since the epoch, told apart by size.
pub fn epoch(n: i64) -> Option<Timestamp> {
    if n.abs() >= 100_000_000_000 { millis(n) } else { seconds(n) }
}

pub fn rfc3339(s: &str) -> Option<Timestamp> {
    s.parse().ok()
}

/// A time as agents write it in JSON: RFC 3339, a UTC "YYYY-MM-DD HH:MM:SS", or seconds or
/// milliseconds since the epoch.
pub fn json_time(v: &serde_json::Value) -> Option<Timestamp> {
    match v {
        serde_json::Value::String(s) => text_time(s),
        serde_json::Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).and_then(epoch),
        _ => None,
    }
}

/// RFC 3339, or a date and time without an offset, taken as UTC.
pub fn text_time(s: &str) -> Option<Timestamp> {
    rfc3339(s).or_else(|| {
        s.parse::<jiff::civil::DateTime>().ok()?.to_zoned_datetime(jiff::tz::TimeZone::UTC).ok().map(|z| z.timestamp())
    })
}

/// The text of what the user typed, if this record is a user's message, in any of the shapes
/// agents write: {"type":"user",...}, {"role":"user",...} or {"message":{"role":"user",...}},
/// with the text in a string or in a list of parts.
pub fn user_text(record: &serde_json::Value) -> Option<String> {
    let is_user =
        |v: &serde_json::Value| v.get("role").or_else(|| v.get("type")).and_then(|r| r.as_str()) == Some("user");
    let message = if is_user(record) {
        record.get("message").filter(|m| m.is_object()).unwrap_or(record)
    } else {
        record.get("message").filter(|m| is_user(m))?
    };
    let text = ["content", "parts", "text", "message"].iter().find_map(|k| message.get(*k).and_then(text_of))?;
    Some(text).filter(|t| !t.trim().is_empty())
}

fn text_of(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Array(parts) => {
            let texts: Vec<String> = parts
                .iter()
                .filter(|p| p.get("type").and_then(|t| t.as_str()).is_none_or(|t| t == "text" || t == "input_text"))
                .filter_map(|p| {
                    p.get("text").and_then(|t| t.as_str()).map(String::from).or_else(|| p.as_str().map(String::from))
                })
                .collect();
            (!texts.is_empty()).then(|| texts.join(" "))
        }
        serde_json::Value::Object(o) => o.get("text").and_then(text_of),
        _ => None,
    }
}

/// The first user message among JSON lines.
pub fn first_user_text(buf: &[u8]) -> Option<String> {
    buf.split(|&b| b == b'\n')
        .filter(|l| memchr::memmem::find(l, b"user").is_some())
        .filter_map(|l| serde_json::from_slice::<serde_json::Value>(l).ok())
        .find_map(|v| user_text(&v))
}

/// The first line of a buffer, read as JSON.
pub fn first_json(buf: &[u8]) -> Option<serde_json::Value> {
    let line = buf.split(|&b| b == b'\n').next()?;
    serde_json::from_slice(line).ok()
}

pub fn read_json(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// A string field of a JSON object, if it is set and not blank.
pub fn str_of<'a>(v: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    v.get(key)?.as_str().filter(|s| !s.trim().is_empty())
}

/// Up to `limit` bytes from the start of a file.
pub fn read_head(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    File::open(path)?.take(limit).read_to_end(&mut buf)?;
    Ok(buf)
}

/// The last `limit` bytes of a file, and whether that is all of it.
pub fn read_tail(path: &Path, limit: u64) -> io::Result<(Vec<u8>, bool)> {
    let mut f = File::open(path)?;
    let size = f.metadata()?.len();
    let start = size.saturating_sub(limit);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf)?;
    Ok((buf, start == 0))
}

/// The lines of `buf` that start with `prefix`.
pub fn lines_starting<'a>(buf: &'a [u8], prefix: &'a [u8]) -> impl Iterator<Item = &'a [u8]> + 'a {
    let finder = memchr::memmem::Finder::new(prefix);
    let mut pos = 0;
    std::iter::from_fn(move || {
        while pos < buf.len() {
            let found = finder.find(&buf[pos..])? + pos;
            pos = found + prefix.len();
            if found == 0 || buf[found - 1] == b'\n' {
                let end = memchr::memchr(b'\n', &buf[found..]).map_or(buf.len(), |e| found + e);
                pos = end;
                return Some(&buf[found..end]);
            }
        }
        None
    })
}

/// The string value of the first `"key":"..."` in `buf`, read as JSON.
pub fn json_str_field(buf: &[u8], key: &str) -> Option<String> {
    json_str_after(buf, &format!("\"{key}\":\""))
}

/// The JSON string that starts with the last character of the first `needle` in `buf`, which
/// is its opening quote.
pub fn json_str_after(buf: &[u8], needle: &str) -> Option<String> {
    let finder = memchr::memmem::Finder::new(needle.as_bytes());
    for at in finder.find_iter(buf) {
        let start = at + needle.len() - 1;
        let mut values = serde_json::Deserializer::from_slice(&buf[start..]).into_iter::<String>();
        if let Some(Ok(v)) = values.next() {
            return Some(v);
        }
    }
    None
}

/// The top-level scalar keys of a simple YAML mapping, such as Copilot's workspace.yaml: plain,
/// quoted and block (| and >) values. Nested values are skipped.
pub fn yaml_scalars(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if line.starts_with([' ', '\t', '#', '-']) || line.trim().is_empty() {
            continue;
        }
        let Some((key, rest)) = line.split_once(':') else { continue };
        let rest = rest.trim();
        let value = if let Some(style) = rest.strip_prefix(['|', '>']) {
            let folded = rest.starts_with('>');
            let keep_last = !style.starts_with('-');
            let mut block = Vec::new();
            while let Some(next) = lines.peek() {
                if !next.is_empty() && !next.starts_with([' ', '\t']) {
                    break;
                }
                block.push(next.trim());
                lines.next();
            }
            while block.last() == Some(&"") {
                block.pop();
            }
            let mut v = block.join(if folded { " " } else { "\n" });
            if keep_last && !v.is_empty() {
                v.push('\n');
            }
            v
        } else if let Some(q) = rest.strip_prefix('\'') {
            q.strip_suffix('\'').unwrap_or(q).replace("''", "'")
        } else if rest.starts_with('"') {
            serde_json::from_str::<String>(rest).unwrap_or_else(|_| rest.trim_matches('"').to_string())
        } else {
            match rest {
                "~" | "null" => String::new(),
                _ => rest.split(" #").next().unwrap_or(rest).to_string(),
            }
        };
        out.push((key.trim().to_string(), value));
    }
    out
}

/// Whether `program` is in a directory on $PATH.
pub fn on_path(program: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else { return false };
    let names: Vec<String> = if cfg!(windows) {
        [".exe", ".cmd", ".bat", ".ps1", ""].iter().map(|x| format!("{program}{x}")).collect()
    } else {
        vec![program.to_string()]
    };
    std::env::split_paths(&path).any(|dir| names.iter().any(|n| is_program(&dir.join(n))))
}

fn is_program(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// Whether this user's process `pid` is running, and on Linux, started at `start`, in clock
/// ticks after boot, if given, as a process with a reused ID didn't. Unknown on Windows, so
/// false there.
pub fn running(pid: u32, start: Option<&str>) -> bool {
    #[cfg(unix)]
    {
        let Ok(id) = libc::pid_t::try_from(pid) else { return false };
        // 0 and below would signal process groups.
        if id <= 1 {
            return false;
        }
        // Only this user's: another user's process with that ID was given it later.
        if unsafe { libc::kill(id, 0) } != 0 {
            return false;
        }
        #[cfg(target_os = "linux")]
        if let Some(start) = start
            && let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat"))
            && let Some(rest) = stat.rfind(')').map(|i| &stat[i + 1..])
        {
            // Field 22, counting the name in parentheses as field 2.
            return rest.split_whitespace().nth(19) == Some(start);
        }
        let _ = start;
        true
    }
    #[cfg(not(unix))]
    {
        let _ = (pid, start);
        false
    }
}

#[cfg(unix)]
pub fn uid() -> u32 {
    unsafe { libc::getuid() }
}

/// Makes the missing directories of `path`, private to this user: Claude Code refuses a
/// temporary directory that others can read.
pub fn create_dir_private(path: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaml() {
        let text = "id: abc\nname: |-\n  Please update:\n\n  - one\n  - two\nuser_named: false\n\
                    quoted: 'it''s ok'\ndq: \"a\\tb\"\nempty:\nnested:\n  k: v\nfold: >\n  a\n  b\n\ncwd: /home/x # c\n";
        let kv = yaml_scalars(text);
        let get = |k: &str| kv.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str());
        assert_eq!(get("id"), Some("abc"));
        assert_eq!(get("name"), Some("Please update:\n\n- one\n- two"));
        assert_eq!(get("user_named"), Some("false"));
        assert_eq!(get("quoted"), Some("it's ok"));
        assert_eq!(get("dq"), Some("a\tb"));
        assert_eq!(get("empty"), Some(""));
        assert_eq!(get("k"), None);
        assert_eq!(get("fold"), Some("a b\n"));
        assert_eq!(get("cwd"), Some("/home/x"));
    }

    #[test]
    fn lines() {
        let buf = b"{\"type\":\"a\",\"x\":1}\n{\"type\":\"b\"}\nnot {\"type\":\"a\"}\n{\"type\":\"a\",\"x\":2}";
        let found: Vec<_> = lines_starting(buf, b"{\"type\":\"a\"").collect();
        assert_eq!(found, vec![&b"{\"type\":\"a\",\"x\":1}"[..], &b"{\"type\":\"a\",\"x\":2}"[..]]);
    }

    #[test]
    fn json_fields() {
        let buf = br#"{"x":1,"cwd":"/a \"b\"\\c","cwd":"/second"}"#;
        assert_eq!(json_str_field(buf, "cwd").as_deref(), Some("/a \"b\"\\c"));
        assert_eq!(json_str_field(buf, "missing"), None);
        assert_eq!(json_str_field(br#""cwd":"cut"#, "cwd"), None);
    }

    #[test]
    fn dashes() {
        assert_eq!(dashed(Path::new("/home/u/src/a_b.c")), "-home-u-src-a-b-c");
        assert_eq!(dashed(Path::new("/é/🦀")), "-----");
    }

    #[test]
    fn resolves() {
        assert_eq!(resolve(Path::new("/r/.git/worktrees/w"), "../.."), Path::new("/r/.git"));
        assert_eq!(resolve(Path::new("/w"), "./../r/.git/worktrees/w"), Path::new("/r/.git/worktrees/w"));
        #[cfg(unix)]
        assert_eq!(resolve(Path::new("/w"), "/r/.git/worktrees/w"), Path::new("/r/.git/worktrees/w"));
    }

    #[test]
    fn uuids() {
        assert!(is_uuid("c9358548-a3cb-4033-852a-5d2732d0ad3d"));
        assert!(!is_uuid("c9358548-a3cb-4033-852a-5d2732d0ad3"));
        assert!(!is_uuid("c9358548xa3cb-4033-852a-5d2732d0ad3d"));
    }

    #[test]
    fn user_texts() {
        let v = |s: &str| serde_json::from_str::<serde_json::Value>(s).unwrap();
        assert_eq!(user_text(&v(r#"{"type":"user","content":"hi"}"#)).as_deref(), Some("hi"));
        assert_eq!(
            user_text(&v(r#"{"type":"message","message":{"role":"user","content":[{"type":"text","text":"a"},{"type":"image"},{"type":"text","text":"b"}]}}"#)).as_deref(),
            Some("a b")
        );
        assert_eq!(
            user_text(&v(r#"{"type":"user","message":{"role":"user","parts":[{"text":"q"}]}}"#)).as_deref(),
            Some("q")
        );
        assert_eq!(user_text(&v(r#"{"type":"gemini","content":"no"}"#)), None);
        assert_eq!(user_text(&v(r#"{"role":"user","content":"  "}"#)), None);
        let lines = b"{\"type\":\"session\"}\n{\"role\":\"assistant\",\"content\":\"x\"}\n{\"role\":\"user\",\"content\":\"first\"}\n";
        assert_eq!(first_user_text(lines).as_deref(), Some("first"));
    }

    #[test]
    fn times() {
        let utc = |s: &str| s.parse::<Timestamp>().ok();
        assert_eq!(text_time("2026-12-01 10:00:00"), utc("2026-12-01T10:00:00Z"));
        assert_eq!(text_time("2026-12-01T10:00:00+10:00"), utc("2026-12-01T00:00:00Z"));
        assert_eq!(json_time(&serde_json::json!(1_796_000_000)), seconds(1_796_000_000));
        assert_eq!(json_time(&serde_json::json!(1_796_000_000_000i64)), millis(1_796_000_000_000));
        assert_eq!(json_time(&serde_json::json!(1_796_000_000.5)), seconds(1_796_000_000));
        assert_eq!(json_time(&serde_json::json!(null)), None);
    }

    #[test]
    fn epochs() {
        assert_eq!(epoch(1_797_216_335), seconds(1_797_216_335));
        assert_eq!(epoch(1_797_216_335_314), millis(1_797_216_335_314));
    }
}
