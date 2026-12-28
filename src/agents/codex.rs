//! Codex CLI writes each session to ~/.codex/sessions/YYYY/MM/DD/rollout-<time>-<id>.jsonl
//! (.jsonl.zst once compressed) and indexes them in ~/.codex/state_<n>.sqlite. It keeps no
//! scratch directory. What it remembers of all projects is in ~/.codex/memories, or in
//! ~/.codex/memories_v2 for those who turned memories on later.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::{Location, each};
use crate::session::{Agent, Session, Transcript};
use crate::util::{self, env_dir};

const HEAD: u64 = 1 << 20;

pub fn home() -> PathBuf {
    env_dir("CODEX_HOME").unwrap_or_else(|| util::home().join(".codex"))
}

pub fn locations() -> Vec<Location> {
    let home = home();
    let mut found = vec![Location::new("rollouts", home.join("sessions"))];
    if let Some(db) = state_db(&db_home()) {
        found.push(Location::new("index", db));
    }
    found
}

pub fn scan() -> Vec<Session> {
    scan_in(&home(), &db_home())
}

pub fn scan_in(home: &Path, db_home: &Path) -> Vec<Session> {
    let home = home.to_path_buf();
    let names = thread_names(&home);
    let mut sessions = state_db(db_home).map(|db| from_db(&db, &home)).unwrap_or_default();
    let seen: HashSet<String> = sessions.iter().map(|s| s.id.clone()).collect();

    let rollouts: Vec<PathBuf> = rollout_files(&home.join("sessions"))
        .into_iter()
        .filter(|p| rollout_id(p).is_some_and(|id| !seen.contains(id)))
        .collect();
    // A thread rewound to an earlier point goes on in a new file, so keep the newest.
    let mut found: HashMap<String, Session> = HashMap::new();
    for s in each(&rollouts, |p| from_rollout(p)) {
        if found.get(&s.id).is_none_or(|old| old.updated < s.updated) {
            found.insert(s.id.clone(), s);
        }
    }
    sessions.extend(found.into_values());

    let memory = memory(&home);
    for session in &mut sessions {
        session.memory = memory.clone();
        if let Some(name) = names.get(&session.id) {
            session.title = util::one_line(name);
        }
    }
    sessions
}

/// The memory directory in use: the first version's if there is one, unless the config file
/// chooses the second.
fn memory(home: &Path) -> Option<PathBuf> {
    let config = std::fs::read_to_string(home.join("config.toml")).unwrap_or_default();
    let config: toml::Table = toml::from_str(&config).unwrap_or_default();
    let version = config.get("memories").and_then(|m| m.get("version")).and_then(|v| v.as_str());
    let names = if version == Some("v2") { ["memories_v2", "memories"] } else { ["memories", "memories_v2"] };
    super::memory(names.map(|n| home.join(n)))
}

/// Where the state database is, which CODEX_SQLITE_HOME can move.
fn db_home() -> PathBuf {
    env_dir("CODEX_SQLITE_HOME").unwrap_or_else(home)
}

/// The newest state_<n>.sqlite.
fn state_db(home: &Path) -> Option<PathBuf> {
    super::entries(home)
        .into_iter()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let n: u32 = name.strip_prefix("state_")?.strip_suffix(".sqlite")?.parse().ok()?;
            Some((n, e.path()))
        })
        .max()
        .map(|(_, p)| p)
}

fn from_db(db: &Path, home: &Path) -> Vec<Session> {
    let Some(conn) = super::open_db(db) else { return Vec::new() };
    let cols = super::columns(&conn, "threads");
    let has = |c: &str| cols.iter().any(|x| x == c);
    if !["id", "cwd", "rollout_path", "updated_at"].iter().all(|c| has(c)) {
        return Vec::new();
    }
    let ms = |c: &str| {
        if has(&format!("{c}_ms")) { format!("coalesce({c}_ms, {c} * 1000)") } else { format!("{c} * 1000") }
    };
    // A name the user gave comes before the title Codex took from the first message.
    let title = match (has("name"), has("title")) {
        (true, true) => "coalesce(nullif(name, ''), title)",
        (true, false) => "name",
        (false, true) => "title",
        (false, false) => "''",
    };
    let mut wheres = Vec::new();
    if has("archived") {
        wheres.push("archived = 0".to_string());
    }
    // Subagents, reviews and memory work run as threads of their own.
    if has("thread_source") {
        wheres.push(
            "coalesce(thread_source, 'user') not in ('subagent', 'guardian_review', 'memory_consolidation')".into(),
        );
    }
    if has("source") {
        wheres.push("source not like '{\"subagent\"%'".into());
    }
    let sql = format!(
        "select id, cwd, rollout_path, {title}, {created}, {updated} from threads{where_}",
        created = if has("created_at") { ms("created_at") } else { "null".into() },
        updated = ms("updated_at"),
        where_ = if wheres.is_empty() { String::new() } else { format!(" where {}", wheres.join(" and ")) },
    );
    super::query(&conn, &sql, |row| {
        let id: String = row.get(0)?;
        let cwd: String = row.get(1)?;
        let rollout = PathBuf::from(row.get::<_, String>(2)?);
        let title: String = row.get::<_, Option<String>>(3)?.unwrap_or_default();
        let created = row.get::<_, Option<i64>>(4)?.and_then(util::millis);
        let updated = row.get::<_, Option<i64>>(5)?.and_then(util::millis);
        let updated = updated.into_iter().chain(util::mtime(&rollout)).max();
        let state = rollout.parent().filter(|p| p.is_dir()).unwrap_or(home).to_path_buf();
        Ok(updated.map(|updated| {
            let mut s = Session::new(Agent::Codex, id, updated, state).title(&title);
            s.cwd = Some(PathBuf::from(cwd)).filter(|c| !c.as_os_str().is_empty());
            s.transcript = readable(&rollout).then(|| Transcript::File(rollout.clone()));
            s.created = created;
            s
        }))
    })
}

fn from_rollout(path: &Path) -> Option<Session> {
    let id = rollout_id(path)?;
    let mut s = Session::new(Agent::Codex, id, util::mtime(path)?, path.parent()?.to_path_buf());
    if path.extension().is_some_and(|x| x == "zst") {
        return Some(s);
    }
    let head = util::read_head(path, HEAD).ok()?;
    s.transcript = Some(Transcript::File(path.to_path_buf()));
    s.cwd = util::json_str_field(&head, "cwd").map(PathBuf::from);
    s.created = util::json_str_field(&head, "timestamp").and_then(|t| util::rfc3339(&t));
    let prompt = head
        .split(|&b| b == b'\n')
        .filter(|l| [&b"\"user_message\""[..], b"\"UserMessage\""].iter().any(|k| memchr::memmem::find(l, k).is_some()))
        .filter_map(|l| serde_json::from_slice(l).ok())
        .filter_map(|v| crate::messages::message_of(&v))
        .find(|m| m.user);
    Some(s.title(prompt.map(|m| m.text).as_deref().unwrap_or_default()))
}

/// Whether acd can read a rollout's messages: not once Codex has compressed it.
fn readable(rollout: &Path) -> bool {
    rollout.extension().is_some_and(|x| x == "jsonl") && rollout.is_file()
}

/// The thread ID in rollout-<time>-<id>.jsonl, or .jsonl.zst, or rollout-<time>-<id>_<n>.jsonl
/// for a thread that was rewound.
fn rollout_id(path: &Path) -> Option<&str> {
    let name = path.file_name()?.to_str()?;
    let stem = name.strip_suffix(".jsonl").or_else(|| name.strip_suffix(".jsonl.zst"))?;
    let rest = stem.strip_prefix("rollout-")?.get("YYYY-MM-DDTHH-MM-SS-".len()..)?;
    let id = rest.get(..36)?;
    (util::is_uuid(id) && (rest.len() == 36 || rest[36..].starts_with('_'))).then_some(id)
}

fn rollout_files(sessions: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for year in super::subdirs(sessions) {
        for month in super::subdirs(&year) {
            for day in super::subdirs(&month) {
                for e in super::entries(&day) {
                    let p = e.path();
                    if rollout_id(&p).is_some() {
                        found.push(p);
                    }
                }
            }
        }
    }
    found
}

/// Names given to threads, from session_index.jsonl; later lines win.
fn thread_names(home: &Path) -> HashMap<String, String> {
    #[derive(serde::Deserialize)]
    struct Entry {
        id: String,
        thread_name: Option<String>,
    }
    let text = std::fs::read_to_string(home.join("session_index.jsonl")).unwrap_or_default();
    text.lines()
        .filter_map(|l| serde_json::from_str::<Entry>(l).ok())
        .filter_map(|e| Some((e.id, e.thread_name.filter(|n| !n.trim().is_empty())?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollout_ids() {
        let p = Path::new("/x/rollout-2026-12-09T17-38-32-01a259bd-5f4e-75b2-b6a1-fb82237f3986.jsonl");
        assert_eq!(rollout_id(p), Some("01a259bd-5f4e-75b2-b6a1-fb82237f3986"));
        let zst = Path::new("/x/rollout-2026-12-09T17-38-32-01a259bd-5f4e-75b2-b6a1-fb82237f3986.jsonl.zst");
        assert_eq!(rollout_id(zst), Some("01a259bd-5f4e-75b2-b6a1-fb82237f3986"));
        assert_eq!(rollout_id(Path::new("/x/rollout-short.jsonl")), None);
        assert_eq!(rollout_id(Path::new("/x/other-01a259bd-5f4e-75b2-b6a1-fb82237f3986.jsonl")), None);
        // A rewound thread goes on in a file named for the thread and the new rollout.
        let rewound = "/x/rollout-2026-12-09T17-38-32-01a259bd-5f4e-75b2-b6a1-fb82237f3986_01a259bd-0000-7000-8000-000000000001.jsonl";
        assert_eq!(rollout_id(Path::new(rewound)), Some("01a259bd-5f4e-75b2-b6a1-fb82237f3986"));
        let bad = "/x/rollout-2026-12-09T17-38-32-01a259bd-5f4e-75b2-b6a1-fb82237f3986x.jsonl";
        assert_eq!(rollout_id(Path::new(bad)), None);
    }
}
