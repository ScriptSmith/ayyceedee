//! Claude Code keeps a transcript of each session in ~/.claude/projects/<project>/<id>.jsonl, and
//! gives each session a scratchpad in its temporary directory: <tmp>/claude-<uid>/s/<key>/scratchpad,
//! where <key> comes from the session ID, or <tmp>/claude-<uid>/<project>/<id>/scratchpad in
//! older versions. What it remembers of a project is in ~/.claude/projects/<project>/memory.

use std::collections::{HashMap, HashSet};
use std::io::BufRead;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::{Location, each};
use crate::session::{Agent, Running, Session, Transcript};
use crate::util::{self, env_dir};

const HEAD_FIRST: u64 = 1 << 16;
const HEAD: u64 = 1 << 20;
const TAIL: u64 = 1 << 20;

pub fn config_dir() -> PathBuf {
    env_dir("CLAUDE_CONFIG_DIR").unwrap_or_else(|| util::home().join(".claude"))
}

/// The per-user temporary directory, as Claude Code names it: CLAUDE_CODE_TMPDIR, or /tmp on
/// macOS, or the system's temporary directory as Node finds it, then claude-<uid>.
pub fn tmp_root() -> PathBuf {
    let system = if cfg!(target_os = "macos") {
        Some(PathBuf::from("/tmp"))
    } else if cfg!(windows) {
        ["TEMP", "TMP"].iter().find_map(|v| env_dir(v))
    } else {
        ["TMPDIR", "TMP", "TEMP"].iter().find_map(|v| env_dir(v))
    };
    let base = env_dir("CLAUDE_CODE_TMPDIR").or(system).unwrap_or_else(std::env::temp_dir);
    #[cfg(unix)]
    let root = base.join(format!("claude-{}", util::uid()));
    #[cfg(not(unix))]
    let root = base.join("claude");
    root.canonicalize().unwrap_or(root)
}

/// The directory under <tmp>/claude-<uid>/s that holds a session's scratchpad: the first eight
/// bytes of the SHA-256 of its ID, as a big-endian number, in twelve decimal digits.
pub fn scratch_key(id: &str) -> String {
    let digest = Sha256::digest(id.as_bytes());
    let n = u64::from_be_bytes(digest[..8].try_into().unwrap());
    format!("{:012}", n % 1_000_000_000_000)
}

pub fn locations() -> Vec<Location> {
    vec![Location::new("transcripts", config_dir().join("projects")), Location::new("scratchpads", tmp_root())]
}

pub fn scan() -> Vec<Session> {
    scan_in(&config_dir(), &tmp_root())
}

pub fn scan_in(config: &Path, tmp: &Path) -> Vec<Session> {
    let projects = config.join("projects");
    let mut transcripts = Vec::new();
    for project in super::subdirs(&projects) {
        for entry in super::entries(&project) {
            let path = entry.path();
            let id = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
            if path.extension().is_some_and(|e| e == "jsonl") && util::is_uuid(id) {
                transcripts.push(path);
            }
        }
    }
    let mut sessions: Vec<Session> = each(&transcripts, |path| read_transcript(path, tmp, config));
    let known: HashSet<PathBuf> = sessions.iter().filter_map(|s| s.files.clone()).collect();
    sessions.extend(orphan_scratchpads(tmp, &known));
    let open = running(config);
    for s in &mut sessions {
        s.running = open.get(&s.id).copied();
    }
    sessions
}

/// The sessions open now, from the file each Claude Code process keeps in sessions/, named
/// after its process ID.
fn running(config: &Path) -> HashMap<String, Running> {
    let mut open = HashMap::new();
    for entry in super::entries(&config.join("sessions")) {
        let path = entry.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        let Some(pid) = name.strip_suffix(".json").and_then(|p| p.parse::<u32>().ok()) else { continue };
        let Some(v) = util::read_json(&path) else { continue };
        let Some(id) = util::str_of(&v, "sessionId") else { continue };
        if !util::running(pid, util::str_of(&v, "procStart")) {
            continue;
        }
        let state = match util::str_of(&v, "status") {
            Some("busy") => Running::Working,
            Some("idle") => Running::Waiting,
            _ => Running::Open,
        };
        open.insert(id.to_string(), state);
    }
    open
}

fn read_transcript(path: &Path, tmp: &Path, config: &Path) -> Option<Session> {
    let id = path.file_stem()?.to_str()?;
    let project_dir = path.parent()?;
    let project = project_dir.file_name()?;
    let updated = util::mtime(path)?;
    let own_dir = project_dir.join(id);
    let state = if own_dir.is_dir() { own_dir } else { project_dir.to_path_buf() };
    let mut session = Session::new(Agent::Claude, id, updated, state);
    session.transcript = Some(Transcript::File(path.to_path_buf()));

    // The first records usually say where the session ran, but snapshots and attachments can
    // push them further in.
    let mut head = util::read_head(path, HEAD_FIRST).ok()?;
    // Subagents' transcripts, which older versions kept beside the session's.
    let first = head.split(|&b| b == b'\n').next().unwrap_or_default();
    if memchr::memmem::find(first, b"\"isSidechain\":true").is_some() {
        return None;
    }
    if util::json_str_field(&head, "cwd").is_none() && head.len() as u64 == HEAD_FIRST {
        head = util::read_head(path, HEAD).ok()?;
    }
    session.cwd = util::json_str_field(&head, "cwd").map(PathBuf::from);
    session.created = util::json_str_field(&head, "timestamp").and_then(|t| util::rfc3339(&t));

    let mut titles = Titles::default();
    let (tail, whole) = util::read_tail(path, TAIL).ok()?;
    titles.read(&tail);
    // /cd moves a session to another directory and records where.
    let key = b"\"relocatedCwd\":\"";
    if let Some(at) = memchr::memmem::rfind(&tail, key)
        && let Some(moved) = util::json_str_after(&tail[at..], "\"relocatedCwd\":\"")
    {
        session.cwd = Some(PathBuf::from(moved));
    }
    if titles.best().is_none() && !whole {
        titles.read_file(path);
    }
    let prompt = || util::first_user_text(&head).filter(|t| !t.trim_start().starts_with('<'));
    let title = titles.best().map(String::from).or_else(prompt).or_else(|| slash_command(&head));
    session = session.title(&title.unwrap_or_default());

    let new = tmp.join("s").join(scratch_key(id)).join("scratchpad");
    let old = tmp.join(project).join(id).join("scratchpad");
    session.files = Some(if !new.exists() && old.exists() { old } else { new });
    session.memory = memory(config, project_dir, session.cwd.as_deref());
    Some(session)
}

/// Where Claude Code keeps its memory of the project a session ran in. It names the directory
/// after the repository, so that worktrees and subdirectories share one, while transcripts go
/// by the directory the session ran in.
fn memory(config: &Path, project_dir: &Path, cwd: Option<&Path>) -> Option<PathBuf> {
    let root = cwd.and_then(|cwd| util::repository(still_there(cwd)?));
    if let Some(dir) = memory_setting(config, root.as_deref(), cwd) {
        return super::memory([dir]);
    }
    let shared = root.map(|root| config.join("projects").join(util::dashed(&root)).join("memory"));
    super::memory(shared.into_iter().chain([project_dir.join("memory")]))
}

/// The directory a session ran in, or if that was a worktree Claude Code made in
/// <repository>/.claude/worktrees and has since removed, the repository.
fn still_there(cwd: &Path) -> Option<&Path> {
    if cwd.is_dir() {
        return Some(cwd);
    }
    cwd.ancestors().find(|d| d.ends_with(".claude/worktrees"))?.parent()?.parent()
}

/// The autoMemoryDirectory setting, from the project's local settings, which are at the top of
/// its repository, its shared ones or the user's.
fn memory_setting(config: &Path, root: Option<&Path>, cwd: Option<&Path>) -> Option<PathBuf> {
    let project = |dir: &Path, name: &str| dir.join(".claude").join(name);
    let files = [
        root.map(|d| project(d, "settings.local.json")),
        cwd.map(|d| project(d, "settings.local.json")),
        cwd.map(|d| project(d, "settings.json")),
        Some(config.join("settings.json")),
    ];
    files.into_iter().flatten().find_map(|file| {
        let settings = util::read_json(&file)?;
        let dir = util::str_of(&settings, "autoMemoryDirectory")?;
        let dir = dir.strip_prefix("~/").map_or_else(|| PathBuf::from(dir), |rest| util::home().join(rest));
        dir.is_absolute().then_some(dir)
    })
}

/// The first slash command run in a session, such as /mcp, for sessions that had nothing else.
fn slash_command(head: &[u8]) -> Option<String> {
    let (open, close) = (b"<command-name>", b"</command-name>");
    let start = memchr::memmem::find(head, open)? + open.len();
    let len = memchr::memmem::find(&head[start..], close)?;
    let name = std::str::from_utf8(&head[start..start + len]).ok()?.trim();
    (!name.is_empty() && name.len() < 64).then(|| name.to_string())
}

/// The titles a transcript records. Claude Code appends them again near the end as a session
/// goes on, so the end of the file usually has them.
#[derive(Default)]
struct Titles {
    custom: Option<String>,
    ai: Option<String>,
    summary: Option<String>,
    last_prompt: Option<String>,
}

const TITLE_RECORDS: [&[u8]; 4] =
    [b"{\"type\":\"custom-title\"", b"{\"type\":\"ai-title\"", b"{\"type\":\"summary\"", b"{\"type\":\"last-prompt\""];

impl Titles {
    fn read(&mut self, buf: &[u8]) {
        for prefix in TITLE_RECORDS {
            for line in util::lines_starting(buf, prefix) {
                self.take(line);
            }
        }
    }

    /// The whole transcript, a line at a time, for sessions whose titles are not near the end.
    fn read_file(&mut self, path: &Path) {
        let Ok(file) = std::fs::File::open(path) else { return };
        let mut reader = std::io::BufReader::with_capacity(1 << 20, file);
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            if TITLE_RECORDS.iter().any(|p| line.starts_with(p)) {
                self.take(&line);
            }
            line.clear();
        }
    }

    fn take(&mut self, line: &[u8]) {
        let Ok(record) = serde_json::from_slice::<serde_json::Value>(line) else { return };
        let get = |k: &str| record.get(k).and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()).map(String::from);
        match record.get("type").and_then(|t| t.as_str()) {
            Some("custom-title") => self.custom = get("customTitle").or(self.custom.take()),
            Some("ai-title") => self.ai = get("aiTitle").or(self.ai.take()),
            Some("summary") => self.summary = get("summary").or(self.summary.take()),
            Some("last-prompt") => self.last_prompt = get("lastPrompt").or(self.last_prompt.take()),
            _ => {}
        }
    }

    fn best(&self) -> Option<&str> {
        [&self.custom, &self.ai, &self.summary, &self.last_prompt].into_iter().flatten().next().map(String::as_str)
    }
}

/// Scratchpads with files in them whose transcripts are gone, or kept in another config
/// directory.
fn orphan_scratchpads(tmp: &Path, known: &HashSet<PathBuf>) -> Vec<Session> {
    let mut found = Vec::new();
    for dir in super::subdirs(tmp) {
        let in_s = dir.file_name().is_some_and(|n| n == "s");
        for session_dir in super::subdirs(&dir) {
            let name = session_dir.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
            let valid =
                if in_s { name.len() == 12 && name.bytes().all(|b| b.is_ascii_digit()) } else { util::is_uuid(&name) };
            let scratchpad = session_dir.join("scratchpad");
            if !valid || known.contains(&scratchpad) || !has_entries(&scratchpad) {
                continue;
            }
            let Some(updated) = util::mtime(&scratchpad) else { continue };
            let mut session = Session::new(Agent::Claude, name, updated, session_dir.clone()).title("(no transcript)");
            session.files = Some(scratchpad);
            found.push(session);
        }
    }
    found
}

fn has_entries(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratch_keys() {
        assert_eq!(scratch_key("c9358548-a3cb-4033-852a-5d2732d0ad3d"), "287403349054");
    }

    #[test]
    fn slash_commands() {
        let head = br#"{"type":"user","message":{"role":"user","content":"<command-name>/mcp</command-name>
"}}"#;
        assert_eq!(slash_command(head).as_deref(), Some("/mcp"));
        assert_eq!(slash_command(b"{}"), None);
    }

    #[test]
    fn titles() {
        let mut t = Titles::default();
        t.read(
            b"{\"type\":\"user\"}\n{\"type\":\"last-prompt\",\"lastPrompt\":\"fix  it\"}\n\
              {\"type\":\"ai-title\",\"aiTitle\":\"First\"}\n{\"type\":\"ai-title\",\"aiTitle\":\"Second\"}\n",
        );
        assert_eq!(t.best(), Some("Second"));
        t.read(b"{\"type\":\"custom-title\",\"customTitle\":\"Mine\"}\n{\"type\":\"ai-title\",\"aiTitle\":\"Third\"}");
        assert_eq!(t.best(), Some("Mine"));
        let mut only_prompt = Titles::default();
        only_prompt.read(b"{\"type\":\"last-prompt\",\"lastPrompt\":\"fix it\"}");
        assert_eq!(only_prompt.best(), Some("fix it"));
    }
}
