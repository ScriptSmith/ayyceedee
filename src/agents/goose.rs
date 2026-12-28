//! Goose keeps its sessions in ~/.local/share/goose/sessions/sessions.db, and in older versions
//! as <id>.jsonl files in that directory, which it imports into the database once. Its memory
//! extension saves to .goose/memory where the session ran, or ~/.config/goose/memory for all
//! projects.

use std::path::{Path, PathBuf};

use super::{Location, each};
use crate::session::{Agent, Session, Transcript};
use crate::util::{self, env_dir};

pub fn data() -> PathBuf {
    if let Some(root) = env_dir("GOOSE_PATH_ROOT") {
        return root.join("data");
    }
    #[cfg(windows)]
    if let Some(appdata) = env_dir("APPDATA") {
        return appdata.join("Block").join("goose").join("data");
    }
    util::xdg_data().join("goose")
}

/// The memory extension's directory for all projects, which GOOSE_PATH_ROOT doesn't move.
fn global_memory() -> PathBuf {
    #[cfg(windows)]
    if let Some(appdata) = env_dir("APPDATA") {
        return appdata.join("Block").join("goose").join("config").join("memory");
    }
    env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| util::home().join(".config")).join("goose").join("memory")
}

pub fn locations() -> Vec<Location> {
    vec![Location::new("sessions", data().join("sessions"))]
}

pub fn scan() -> Vec<Session> {
    scan_in(&data().join("sessions"), &global_memory())
}

pub fn scan_in(dir: &Path, global_memory: &Path) -> Vec<Session> {
    let mut sessions = sessions(dir);
    for s in &mut sessions {
        let local = s.cwd.as_ref().map(|cwd| cwd.join(".goose").join("memory"));
        s.memory = super::memory(local.into_iter().chain([global_memory.to_path_buf()]));
    }
    sessions
}

fn sessions(dir: &Path) -> Vec<Session> {
    if let Some(conn) = super::open_db(&dir.join("sessions.db")) {
        return from_db(&conn, dir, &dir.join("sessions.db"));
    }
    let files: Vec<PathBuf> = super::entries(dir)
        .into_iter()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl") && std::fs::metadata(p).is_ok_and(|m| m.len() > 0))
        .collect();
    each(&files, |p| from_jsonl(p, dir))
}

fn from_db(conn: &rusqlite::Connection, dir: &Path, db: &Path) -> Vec<Session> {
    let cols = super::columns(conn, "sessions");
    let has = |c: &str| cols.iter().any(|x| x == c);
    if !["id", "working_dir", "updated_at"].iter().all(|c| has(c)) {
        return Vec::new();
    }
    let mut filters = Vec::new();
    if has("session_type") {
        filters.push("coalesce(session_type, 'user') in ('user', 'scheduled', 'acp')");
    }
    if has("archived_at") {
        filters.push("archived_at is null");
    }
    let sql = format!(
        "select id, working_dir, {name}, {description}, {created}, updated_at from sessions {filter}",
        name = if has("name") { "name" } else { "null" },
        description = if has("description") { "description" } else { "null" },
        created = if has("created_at") { "created_at" } else { "null" },
        filter = if filters.is_empty() { String::new() } else { format!("where {}", filters.join(" and ")) },
    );
    super::query(conn, &sql, |row| {
        let id: String = row.get(0)?;
        let cwd: Option<String> = row.get(1)?;
        let name: Option<String> = row.get(2)?;
        let description: Option<String> = row.get(3)?;
        let created = time(row.get_ref(4)?);
        let Some(updated) = time(row.get_ref(5)?) else { return Ok(None) };
        let title = name.filter(|n| !n.trim().is_empty()).or(description).unwrap_or_default();
        let mut s = Session::new(Agent::Goose, id, updated, dir.to_path_buf()).title(&title);
        s.cwd = cwd.filter(|c| !c.is_empty()).map(PathBuf::from);
        s.created = created;
        s.transcript = Some(Transcript::Goose(db.to_path_buf()));
        Ok(Some(s))
    })
}

/// A time column: text, either RFC 3339 or "YYYY-MM-DD HH:MM:SS" in UTC, or a number.
fn time(v: rusqlite::types::ValueRef) -> Option<jiff::Timestamp> {
    match v {
        rusqlite::types::ValueRef::Text(t) => util::text_time(std::str::from_utf8(t).ok()?),
        rusqlite::types::ValueRef::Integer(n) => util::epoch(n),
        _ => None,
    }
}

fn from_jsonl(path: &Path, dir: &Path) -> Option<Session> {
    let id = path.file_stem()?.to_str()?;
    let head = util::read_head(path, 1 << 16).ok()?;
    let meta = util::first_json(&head).unwrap_or_default();
    let updated = meta.get("updated_at").and_then(util::json_time).or_else(|| util::mtime(path))?;
    let mut s = Session::new(Agent::Goose, id, updated, dir.to_path_buf())
        .title(util::str_of(&meta, "description").unwrap_or_default());
    s.cwd = util::str_of(&meta, "working_dir").map(PathBuf::from);
    s.created = meta.get("created_at").and_then(util::json_time).or_else(|| name_time(id));
    s.transcript = Some(Transcript::File(path.to_path_buf()));
    Some(s)
}

/// The local time in a legacy session's name, YYYYMMDD_HHMMSS.
fn name_time(id: &str) -> Option<jiff::Timestamp> {
    let dt = jiff::civil::DateTime::strptime("%Y%m%d_%H%M%S", id).ok()?;
    dt.to_zoned_datetime(jiff::tz::TimeZone::system()).ok().map(|z| z.timestamp())
}
