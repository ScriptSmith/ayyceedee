//! The text of what was said in a session: the user's prompts and the agent's replies, without
//! tool calls, tool output or reasoning. For searching sessions by what was said, and for
//! reading a session back.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;

use crate::session::{Session, Transcript};
use crate::util;

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub user: bool,
    pub text: String,
}

impl Message {
    fn new(user: bool, text: &str) -> Option<Message> {
        let text = text.trim();
        // Commands, their output and reminders the harness adds, rather than what was said.
        if text.is_empty() || (user && text.starts_with('<')) {
            return None;
        }
        Some(Message { user, text: text.to_string() })
    }
}

pub fn read(s: &Session) -> Vec<Message> {
    match &s.transcript {
        Some(Transcript::File(p)) if p.extension().is_some_and(|x| x == "json") => from_json(p),
        Some(Transcript::File(p)) => from_lines(p),
        Some(Transcript::Opencode(db)) => from_opencode(db, &s.id),
        Some(Transcript::Goose(db)) => from_goose(db, &s.id),
        Some(Transcript::Crush(db)) => from_crush(db, &s.id),
        None => Vec::new(),
    }
}

/// Lines longer than this hold tool output or attachments, not something to search.
const LONGEST_LINE: usize = 1 << 20;

fn from_lines(path: &Path) -> Vec<Message> {
    let Ok(buf) = std::fs::read(path) else { return Vec::new() };
    let markers = memchr::memmem::Finder::new(b"\"type\":\"");
    buf.split(|&b| b == b'\n')
        .filter(|l| {
            l.len() < LONGEST_LINE && (markers.find(l).is_some() || memchr::memmem::find(l, b"\"role\"").is_some())
        })
        .filter_map(|l| serde_json::from_slice::<Value>(l).ok())
        .filter_map(|v| message_of(&v))
        .collect()
}

fn from_json(path: &Path) -> Vec<Message> {
    let Some(doc) = util::read_json(path) else { return Vec::new() };
    let list = doc.get("messages").or_else(|| doc.get("history")).and_then(|m| m.as_array());
    list.map(|m| m.iter().filter_map(message_of).collect()).unwrap_or_default()
}

/// The message in one record, in the shapes the agents write.
pub fn message_of(v: &Value) -> Option<Message> {
    let str_at = |v: &Value, path: &[&str]| -> Option<String> {
        let mut cur = v;
        for key in path {
            cur = cur.get(*key)?;
        }
        said(cur)
    };
    match v.get("type").and_then(|t| t.as_str()) {
        // Copilot CLI.
        Some("user.message" | "assistant.message") if v.get("data").and_then(|d| d.get("agentId")).is_some() => {
            return None;
        }
        Some("user.message") => return Message::new(true, &str_at(v, &["data", "content"])?),
        Some("assistant.message") => return Message::new(false, &str_at(v, &["data", "content"])?),
        // Codex: its events have the plain text; its response items repeat it with context added.
        Some("event_msg") => {
            let payload = v.get("payload")?;
            return match payload.get("type")?.as_str()? {
                "user_message" => Message::new(true, &str_at(payload, &["message"])?),
                "agent_message" => Message::new(false, &str_at(payload, &["message"])?),
                "item_completed" => match payload.get("item")?.get("type")?.as_str()? {
                    "UserMessage" => Message::new(true, &str_at(payload, &["item", "content"])?),
                    "AgentMessage" => Message::new(false, &str_at(payload, &["item", "content"])?),
                    _ => None,
                },
                _ => None,
            };
        }
        Some("response_item" | "session_meta" | "turn_context" | "summary" | "system") => return None,
        _ => {}
    }
    // Kiro CLI: {"payload":{"type":"user","content":...}} and older {"kind":"Prompt","data":...}.
    if let Some(payload) = v.get("payload").filter(|p| p.get("source").and_then(|s| s.as_str()) != Some("hook")) {
        return match payload.get("type").and_then(|t| t.as_str()) {
            Some("user") => Message::new(true, &str_at(payload, &["content"])?),
            Some("assistant") => Message::new(false, &str_at(payload, &["content"])?),
            _ => None,
        };
    }
    if let Some(kind) = v.get("kind").and_then(|k| k.as_str()) {
        let data = v.get("data")?;
        let text = || -> Option<String> {
            let parts = data.get("content")?.as_array()?;
            let texts: Vec<&str> = parts
                .iter()
                .filter(|p| p.get("kind").and_then(|k| k.as_str()) == Some("text"))
                .filter_map(|p| p.get("data").and_then(|d| d.as_str()))
                .collect();
            (!texts.is_empty()).then(|| texts.join("\n\n"))
        };
        return match kind {
            "Prompt" if data.get("meta").and_then(|m| m.get("origin")).is_none_or(|o| o.is_null()) => {
                Message::new(true, &text()?)
            }
            "AssistantMessage" => Message::new(false, &text()?),
            _ => None,
        };
    }
    let flag = |k: &str| v.get(k).and_then(|m| m.as_bool()) == Some(true);
    if flag("isMeta") || flag("isSidechain") || flag("isCompactSummary") || v.get("subtype").is_some() {
        return None;
    }
    let message = v.get("message").filter(|m| m.is_object()).unwrap_or(v);
    // Droid's notices, and what only the model sees.
    if message.get("systemNotice").and_then(|n| n.as_bool()) == Some(true)
        || message.get("visibility").and_then(|n| n.as_str()) == Some("llm_only")
    {
        return None;
    }
    let role =
        [message.get("role"), v.get("role"), v.get("type")].into_iter().flatten().filter_map(|r| r.as_str()).find_map(
            |r| match r {
                "user" | "human" => Some(true),
                "assistant" | "gemini" | "model" | "agent" => Some(false),
                _ => None,
            },
        )?;
    let text = ["content", "parts", "text"].iter().find_map(|k| message.get(*k).and_then(said))?;
    Message::new(role, &text)
}

/// The text in a message's content: a string, or the text parts of a list of parts.
fn said(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Array(parts) => {
            let kinds = ["text", "input_text", "output_text", "Text"];
            let texts: Vec<&str> = parts
                .iter()
                .filter(|p| p.get("type").and_then(|t| t.as_str()).is_none_or(|t| kinds.contains(&t)))
                .filter(|p| p.get("thought").and_then(|t| t.as_bool()) != Some(true))
                .filter_map(|p| p.get("text").and_then(|t| t.as_str()).or_else(|| p.as_str()))
                .collect();
            (!texts.is_empty()).then(|| texts.join("\n\n"))
        }
        Value::Object(o) => o.get("text").and_then(said),
        _ => None,
    }
}

/// OpenCode keeps a prompt's text in its session_message row, and a reply's in its text parts or
/// in older rows its content. Before session_message, both were in part rows.
fn from_opencode(db: &Path, id: &str) -> Vec<Message> {
    let Some(conn) = crate::agents::open_db(db) else { return Vec::new() };
    let v2 = "select m.type, case when m.type = 'user' then json_extract(m.data, '$.text') \
              else coalesce((select group_concat(json_extract(p.data, '$.text'), char(10)) from session_part p \
                             where p.message_id = m.id and p.type = 'text'), json_extract(m.data, '$.content')) end \
              from session_message m where m.session_id = ?1 and m.type in ('user', 'assistant') order by m.seq";
    let found = rows(&conn, v2, id);
    if !found.is_empty() {
        return found;
    }
    let v1 = "select json_extract(m.data, '$.role'), json_extract(p.data, '$.text') from part p \
              join message m on m.id = p.message_id \
              where p.session_id = ?1 and json_extract(p.data, '$.type') = 'text' \
              and coalesce(json_extract(p.data, '$.synthetic'), 0) = 0 \
              and coalesce(json_extract(p.data, '$.ignored'), 0) = 0 \
              order by p.time_created, p.id";
    rows(&conn, v1, id)
}

fn from_goose(db: &Path, id: &str) -> Vec<Message> {
    let Some(conn) = crate::agents::open_db(db) else { return Vec::new() };
    let cols = crate::agents::columns(&conn, "messages");
    let content = ["content_json", "content"].into_iter().find(|c| cols.iter().any(|x| x == c));
    let (Some(content), true) = (content, cols.iter().any(|c| c == "role")) else { return Vec::new() };
    let sql = format!("select role, {content} from messages where session_id = ?1 order by rowid");
    rows(&conn, &sql, id)
}

fn from_crush(db: &Path, id: &str) -> Vec<Message> {
    let Some(conn) = crate::agents::open_db(db) else { return Vec::new() };
    rows(&conn, "select role, parts from messages where session_id = ?1 order by created_at, rowid", id)
}

/// Messages from rows of (role, text), where the text may be JSON parts.
fn rows(conn: &rusqlite::Connection, sql: &str, id: &str) -> Vec<Message> {
    let Ok(mut stmt) = conn.prepare(sql) else { return Vec::new() };
    let found = stmt.query_map([id], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?)));
    let Ok(found) = found else { return Vec::new() };
    found
        .flatten()
        .filter_map(|(role, text)| {
            let user = match role?.as_str() {
                "user" | "human" => true,
                "assistant" | "model" | "agent" => false,
                _ => return None,
            };
            let text = text?;
            let text = match serde_json::from_str::<Value>(&text) {
                Ok(v @ (Value::Array(_) | Value::Object(_))) => parts_text(&v)?,
                _ => text,
            };
            Message::new(user, &text)
        })
        .collect()
}

/// The text in a list of parts such as [{"type":"text","text":"..."}] or
/// [{"type":"text","data":{"text":"..."}}].
fn parts_text(v: &Value) -> Option<String> {
    let parts = v.as_array().map(|a| a.iter().collect::<Vec<_>>()).unwrap_or_else(|| vec![v]);
    let texts: Vec<String> = parts
        .into_iter()
        .filter(|p| p.get("type").and_then(|t| t.as_str()).is_none_or(|t| t == "text"))
        .filter_map(|p| p.get("text").or_else(|| p.get("data").and_then(|d| d.get("text"))).and_then(|t| t.as_str()))
        .map(String::from)
        .collect();
    (!texts.is_empty()).then(|| texts.join("\n"))
}

/// A word of a query to look for in messages. As in the picker, a word with a capital letter
/// matches case-sensitively, and !word excludes what has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    text: String,
    exact_case: bool,
    negate: bool,
}

impl Word {
    pub fn parse(query: &str) -> Vec<Word> {
        query
            .split_whitespace()
            .filter_map(|w| {
                let (negate, w) = match w.strip_prefix('!') {
                    Some(w) => (true, w),
                    None => (false, w),
                };
                let w = w.trim_start_matches(['\'', '^']).trim_end_matches('$');
                let exact_case = w.chars().any(char::is_uppercase);
                let text = if exact_case { w.to_string() } else { w.to_ascii_lowercase() };
                (!text.is_empty()).then_some(Word { text, exact_case, negate })
            })
            .collect()
    }

    fn find_in(&self, text: &str, lower: &str) -> Option<usize> {
        let hay = if self.exact_case { text } else { lower };
        memchr::memmem::find(hay.as_bytes(), self.text.as_bytes())
    }
}

/// A session's messages, ready to search: one message to a line.
#[derive(Default)]
pub struct Searchable {
    text: String,
    lower: String,
    starts: Vec<usize>,
    user: Vec<bool>,
}

impl Searchable {
    pub fn new(messages: &[Message]) -> Searchable {
        let mut text = String::new();
        let mut starts = Vec::with_capacity(messages.len());
        let mut user = Vec::with_capacity(messages.len());
        for m in messages {
            starts.push(text.len());
            user.push(m.user);
            text.push_str(&util::one_line(&m.text));
            text.push('\n');
        }
        // ASCII lowercasing keeps byte offsets the same in both.
        let lower = text.to_ascii_lowercase();
        Searchable { text, lower, starts, user }
    }

    /// From lines of "U text" for the user's messages and "A text" for the agent's.
    fn from_lines(lines: &str) -> Searchable {
        let mut text = String::with_capacity(lines.len());
        let mut starts = Vec::new();
        let mut user = Vec::new();
        for line in lines.lines() {
            let Some((who, said)) = line.split_once(' ') else { continue };
            starts.push(text.len());
            user.push(who == "U");
            text.push_str(said);
            text.push('\n');
        }
        let lower = text.to_ascii_lowercase();
        Searchable { text, lower, starts, user }
    }

    fn to_lines(&self) -> String {
        let mut out = String::with_capacity(self.text.len() + 2 * self.starts.len());
        for (line, user) in self.text.lines().zip(&self.user) {
            out.push_str(if *user { "U " } else { "A " });
            out.push_str(line);
            out.push('\n');
        }
        out
    }

    pub fn len(&self) -> usize {
        self.starts.len()
    }

    /// Whether every word is in `meta` (what the picker shows of the session) or in these
    /// messages, and no !word is in either. If so, the message holding the first word that
    /// `meta` lacks, if any.
    pub fn find(&self, words: &[Word], meta: &str) -> Option<Option<Hit>> {
        let meta_lower = meta.to_ascii_lowercase();
        let mut hit = None;
        for word in words {
            let in_meta = word.find_in(meta, &meta_lower).is_some();
            if word.negate {
                if in_meta || word.find_in(&self.text, &self.lower).is_some() {
                    return None;
                }
            } else if !in_meta {
                let at = word.find_in(&self.text, &self.lower)?;
                hit.get_or_insert_with(|| self.hit(at, word.text.len()));
            }
        }
        Some(hit)
    }

    fn hit(&self, at: usize, len: usize) -> Hit {
        let line = self.starts.partition_point(|&s| s <= at) - 1;
        let start = self.starts[line];
        let end = self.starts.get(line + 1).map_or(self.text.len(), |e| e - 1);
        Hit { index: line, user: self.user[line], line: self.text[start..end].to_string(), at: at - start, len }
    }
}

/// A message that matched, and where in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// Which message, counting from 0.
    pub index: usize,
    pub user: bool,
    pub line: String,
    pub at: usize,
    pub len: usize,
}

impl Hit {
    /// About `width` characters of the message around the match, and where the match is in
    /// them, in characters.
    pub fn snippet(&self, width: usize) -> (String, usize, usize) {
        let before: Vec<char> = self.line[..self.at].chars().collect();
        let matched = self.line[self.at..self.at + self.len].chars().count();
        let lead = (width.saturating_sub(matched) / 3).min(before.len());
        let skip = before.len() - lead;
        let mut out: String = if skip > 0 { "…".into() } else { String::new() };
        let shift = usize::from(skip > 0);
        out.extend(self.line.chars().skip(skip).take(width.saturating_sub(shift)));
        (out, lead + shift, matched)
    }
}

/// Reads each session's messages on a few threads, newest session first, and passes them to
/// `found` with the session's index, until `found` returns false.
pub fn read_each(sessions: &[Session], found: impl Fn(usize, Searchable) -> bool + Sync) {
    let cache = if crate::config::get().cache == Some(false) { None } else { Cache::path() };
    read_each_cached(sessions, cache.as_deref(), found);
}

pub fn read_all(sessions: &[Session]) -> Vec<Searchable> {
    let out = Mutex::new((0..sessions.len()).map(|_| Searchable::default()).collect::<Vec<_>>());
    read_each(sessions, |i, text| {
        out.lock().unwrap()[i] = text;
        true
    });
    out.into_inner().unwrap()
}

fn read_each_cached(sessions: &[Session], cache: Option<&Path>, found: impl Fn(usize, Searchable) -> bool + Sync) {
    let old = cache.map(Cache::load).unwrap_or_default();
    let fresh = Mutex::new(Vec::new());
    let stop = AtomicBool::new(false);
    let indices: Vec<usize> = (0..sessions.len()).collect();
    crate::agents::each(&indices, |&i| {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        let s = &sessions[i];
        let text = match &s.transcript {
            Some(Transcript::File(path)) => {
                let stamp = Stamp::of(path);
                match old.entries.get(path) {
                    Some(e) if Some(e.stamp) == stamp => Searchable::from_lines(&e.lines),
                    _ => {
                        let text = Searchable::new(&read(s));
                        if let Some(stamp) = stamp {
                            fresh.lock().unwrap().push((path.clone(), Entry { stamp, lines: text.to_lines() }));
                        }
                        text
                    }
                }
            }
            _ => Searchable::new(&read(s)),
        };
        if !found(i, text) {
            stop.store(true, Ordering::Relaxed);
        }
        None::<()>
    });
    if let Some(cache) = cache
        && !stop.load(Ordering::Relaxed)
    {
        old.save(cache, sessions, fresh.into_inner().unwrap());
    }
}

/// The text of messages read before, so that transcripts that haven't changed since aren't
/// read again. It is a copy of what was said in sessions, so only its owner can read it.
#[derive(Default)]
struct Cache {
    entries: HashMap<PathBuf, Entry>,
}

struct Entry {
    stamp: Stamp,
    /// As Searchable::to_lines gives them.
    lines: String,
}

/// What changes when a transcript does.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stamp {
    len: u64,
    modified: u128,
}

impl Stamp {
    fn of(path: &Path) -> Option<Stamp> {
        let meta = std::fs::metadata(path).ok()?;
        let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos();
        Some(Stamp { len: meta.len(), modified })
    }
}

const CACHE_HEADER: &str = "acd messages 2\n";

impl Cache {
    fn path() -> Option<PathBuf> {
        let base = if cfg!(target_os = "macos") {
            util::home().join("Library/Caches")
        } else if cfg!(windows) {
            util::env_dir("LOCALAPPDATA")?
        } else {
            util::env_dir("XDG_CACHE_HOME").unwrap_or_else(|| util::home().join(".cache"))
        };
        Some(base.join("ayyceedee").join("messages"))
    }

    /// Entries are "F <length> <modified> <lines> <path>" and then that many lines.
    fn load(path: &Path) -> Cache {
        let mut entries = HashMap::new();
        let Ok(text) = std::fs::read_to_string(path) else { return Cache { entries } };
        let Some(body) = text.strip_prefix(CACHE_HEADER) else { return Cache { entries } };
        let mut rest = body;
        while let Some((head, after)) = rest.split_once('\n') {
            let mut fields = head.splitn(5, ' ');
            let (Some("F"), Some(len), Some(modified), Some(count), Some(file)) =
                (fields.next(), fields.next(), fields.next(), fields.next(), fields.next())
            else {
                break;
            };
            let (Ok(len), Ok(modified), Ok(count)) = (len.parse(), modified.parse(), count.parse::<usize>()) else {
                break;
            };
            let mut end = 0;
            for _ in 0..count {
                match after[end..].find('\n') {
                    Some(n) => end += n + 1,
                    None => return Cache { entries },
                }
            }
            entries.insert(PathBuf::from(file), Entry { stamp: Stamp { len, modified }, lines: after[..end].into() });
            rest = &after[end..];
        }
        Cache { entries }
    }

    /// Writes the entries read now in place of the old ones, dropping those whose transcripts
    /// are gone. Another acd writing at the same time loses nothing worse than its update.
    fn save(mut self, path: &Path, sessions: &[Session], fresh: Vec<(PathBuf, Entry)>) {
        let scanned: std::collections::HashSet<&Path> = sessions
            .iter()
            .filter_map(|s| match &s.transcript {
                Some(Transcript::File(p)) => Some(p.as_path()),
                _ => None,
            })
            .collect();
        let before = self.entries.len();
        self.entries.retain(|p, _| scanned.contains(p.as_path()) || p.exists());
        if fresh.is_empty() && self.entries.len() == before {
            return;
        }
        self.entries.extend(fresh);
        let mut out = String::from(CACHE_HEADER);
        for (file, e) in &self.entries {
            let Some(file) = file.to_str().filter(|f| !f.contains('\n')) else { continue };
            let count = e.lines.bytes().filter(|&b| b == b'\n').count();
            out.push_str(&format!("F {} {} {count} {file}\n", e.stamp.len, e.stamp.modified));
            out.push_str(&e.lines);
        }
        let Some(dir) = path.parent() else { return };
        if util::create_dir_private(dir).is_err() {
            return;
        }
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let written = options.open(&tmp).and_then(|mut f| std::io::Write::write_all(&mut f, out.as_bytes()));
        if written.is_err() || std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(json: &str) -> Option<Message> {
        message_of(&serde_json::from_str(json).unwrap())
    }

    #[test]
    fn shapes() {
        let you = |t: &str| Some(Message { user: true, text: t.into() });
        let agent = |t: &str| Some(Message { user: false, text: t.into() });
        // Claude Code
        assert_eq!(msg(r#"{"type":"user","message":{"role":"user","content":"fix it"}}"#), you("fix it"));
        assert_eq!(
            msg(
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"thinking","thinking":"x"},{"type":"text","text":"Done"},{"type":"tool_use"}]}}"#
            ),
            agent("Done")
        );
        assert_eq!(
            msg(r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"out"}]}}"#),
            None
        );
        assert_eq!(
            msg(r#"{"type":"user","message":{"role":"user","content":"<command-name>/mcp</command-name>"}}"#),
            None
        );
        assert_eq!(msg(r#"{"type":"user","isMeta":true,"message":{"role":"user","content":"meta"}}"#), None);
        // Copilot CLI
        assert_eq!(msg(r#"{"type":"user.message","data":{"content":"Read PLAN.md"}}"#), you("Read PLAN.md"));
        assert_eq!(msg(r#"{"type":"assistant.message","data":{"content":""}}"#), None);
        // Codex
        assert_eq!(msg(r#"{"type":"event_msg","payload":{"type":"user_message","message":"Hello?"}}"#), you("Hello?"));
        assert_eq!(msg(r#"{"type":"event_msg","payload":{"type":"agent_message","message":"Hi"}}"#), agent("Hi"));
        assert_eq!(
            msg(
                r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"ctx"}]}}"#
            ),
            None
        );
        assert_eq!(
            msg(
                r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","content":[{"type":"text","text":"Say hi"}]}}}"#
            ),
            you("Say hi")
        );
        assert_eq!(
            msg(
                r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"AgentMessage","content":[{"type":"Text","text":"hi"}]}}}"#
            ),
            agent("hi")
        );
        assert_eq!(
            msg(
                r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"Reasoning","summary_text":[]}}}"#
            ),
            None
        );
        // Gemini CLI, Pi, Goose
        assert_eq!(msg(r#"{"id":"m","type":"gemini","content":[{"text":"Plan"}]}"#), agent("Plan"));
        assert_eq!(
            msg(r#"{"type":"message","message":{"role":"user","content":[{"type":"text","text":"hey"}]}}"#),
            you("hey")
        );
        assert_eq!(msg(r#"{"role":"assistant","content":[{"type":"text","text":"ok"}]}"#), agent("ok"));
        // Qwen Code, without its thoughts or system records
        assert_eq!(
            msg(
                r#"{"type":"assistant","message":{"role":"model","parts":[{"text":"hmm","thought":true},{"text":"Done"}]}}"#
            ),
            agent("Done")
        );
        assert_eq!(
            msg(r#"{"type":"user","subtype":"slash_command","message":{"role":"user","parts":[{"text":"/x"}]}}"#),
            None
        );
        // Droid
        assert_eq!(
            msg(r#"{"type":"message","message":{"role":"user","content":"hidden","visibility":"llm_only"}}"#),
            None
        );
        // Kiro CLI
        assert_eq!(msg(r#"{"payload":{"type":"user","content":"deploy"}}"#), you("deploy"));
        assert_eq!(msg(r#"{"payload":{"type":"user","content":"hook output","source":"hook"}}"#), None);
        assert_eq!(msg(r#"{"kind":"AssistantMessage","data":{"content":[{"kind":"text","data":"ok"}]}}"#), agent("ok"));
        assert_eq!(
            msg(r#"{"kind":"Prompt","data":{"content":[{"kind":"text","data":"hi"}],"meta":{"origin":null}}}"#),
            you("hi")
        );
        assert_eq!(
            msg(r#"{"kind":"Prompt","data":{"content":[{"kind":"text","data":"x"}],"meta":{"origin":"tool"}}}"#),
            None
        );
        // Copilot's subagents
        assert_eq!(msg(r#"{"type":"user.message","data":{"content":"sub","agentId":"a1"}}"#), None);
    }

    #[test]
    fn searching() {
        let text = Searchable::new(&[
            Message { user: true, text: "Add a --resume flag\nplease".into() },
            Message { user: false, text: "I added the Resume option to the picker.".into() },
        ]);
        let find = |q: &str, meta: &str| text.find(&Word::parse(q), meta);
        let hit = find("picker resume", "").unwrap().unwrap();
        assert!(!hit.user);
        assert_eq!(&hit.line[hit.at..hit.at + hit.len], "picker");
        assert!(find("resume flag", "").unwrap().unwrap().user);
        assert!(find("Resume", "").unwrap().is_some_and(|h| !h.user));
        assert!(find("RESUME", "").is_none());
        assert!(find("resume !picker", "").is_none());
        assert!(find("absent", "").is_none());
        // A word can match what the picker shows instead.
        assert!(find("acd 'resume", "claude ~/src/acd").unwrap().unwrap().user);
        assert_eq!(find("acd", "claude ~/src/acd"), Some(None));
        assert!(find("resume !acd", "claude ~/src/acd").is_none());
        let (snip, at, len) = hit.snippet(20);
        assert_eq!(&snip.chars().skip(at).take(len).collect::<String>(), "picker");
        assert!(snip.starts_with('…'));
    }

    #[test]
    fn caching() {
        let dir = std::env::temp_dir().join(format!("acd-cache-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let transcript = dir.join("t.jsonl");
        let line = |t: &str| format!("{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"{t}\"}}}}\n");
        std::fs::write(&transcript, line("first words")).unwrap();
        let mut s = Session::new(crate::session::Agent::Claude, "x", jiff::Timestamp::now(), dir.clone());
        s.transcript = Some(Transcript::File(transcript.clone()));
        let sessions = vec![s];
        let cache = dir.join("cache/messages");
        let texts = |sessions: &[Session]| {
            let out = Mutex::new(Vec::new());
            read_each_cached(sessions, Some(&cache), |_, t| {
                out.lock().unwrap().push(t.text.clone());
                true
            });
            out.into_inner().unwrap()
        };
        assert_eq!(texts(&sessions), ["first words\n"]);
        let saved = Cache::load(&cache);
        assert_eq!(saved.entries[&transcript].lines, "U first words\n");
        // What the cache holds is used while the transcript is unchanged.
        let mut fake = std::fs::read_to_string(&cache).unwrap();
        fake = fake.replace("U first words", "U cached words");
        std::fs::write(&cache, fake).unwrap();
        assert_eq!(texts(&sessions), ["cached words\n"]);
        std::fs::write(&transcript, line("first words") + &line("second")).unwrap();
        assert_eq!(texts(&sessions), ["first words\nsecond\n"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parts() {
        let v: Value = serde_json::from_str(
            r#"[{"type":"text","data":{"text":"a"}},{"type":"tool_call"},{"type":"text","text":"b"}]"#,
        )
        .unwrap();
        assert_eq!(parts_text(&v).as_deref(), Some("a\nb"));
    }
}
