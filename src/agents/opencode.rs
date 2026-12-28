//! OpenCode keeps its sessions in ~/.local/share/opencode/opencode.db, and in older versions as
//! JSON files in storage/session/<project>/<id>.json. It keeps no scratch directory, and its
//! subagents' sessions are left out. With its home_memory flag on, it remembers things about
//! all projects in ~/.local/share/opencode/files/memory.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use super::Location;
use crate::session::{Agent, Session, Transcript};
use crate::util::{self, env_dir};

pub fn root() -> PathBuf {
    util::xdg_data().join("opencode")
}

/// opencode.db, or the file OPENCODE_DB names, and the databases of other release channels,
/// opencode-<channel>.db. opencode-next.db is only something to migrate from.
fn databases(root: &Path) -> Vec<PathBuf> {
    if let Some(db) = env_dir("OPENCODE_DB") {
        return vec![root.join(db)];
    }
    let mut dbs: Vec<PathBuf> = super::entries(root)
        .into_iter()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("opencode") && n.ends_with(".db") && n != "opencode-next.db")
        })
        .collect();
    dbs.sort();
    dbs
}

pub fn locations() -> Vec<Location> {
    let root = root();
    let mut found: Vec<Location> = databases(&root).into_iter().map(|db| Location::new("database", db)).collect();
    if found.is_empty() {
        found.push(Location::new("database", root.join("opencode.db")));
    }
    // Files from before the database, if they are still there.
    let storage = root.join("storage/session");
    if storage.is_dir() {
        found.push(Location::new("storage", storage));
    }
    found
}

pub fn scan() -> Vec<Session> {
    scan_in(&root())
}

pub fn scan_in(root: &Path) -> Vec<Session> {
    let mut by_id: HashMap<String, Session> = HashMap::new();
    let mut add = |s: Session| match by_id.get(&s.id) {
        Some(old) if old.updated >= s.updated => {}
        _ => {
            by_id.insert(s.id.clone(), s);
        }
    };
    // Moving to session_v2 copied each session and left the old row, which archiving or
    // deleting the session doesn't touch. So an old row counts only if session_v2 never had
    // the session, and the old JSON files only if no database has it.
    let mut known: HashSet<String> = HashSet::new();
    for db in databases(root) {
        let Some(conn) = super::open_db(&db) else { continue };
        let current: HashSet<String> = ids(&conn, "session_v2");
        from_table(&conn, "session_v2", root, &db).into_iter().for_each(&mut add);
        from_table(&conn, "session", root, &db).into_iter().filter(|s| !current.contains(&s.id)).for_each(&mut add);
        known.extend(current);
        known.extend(ids(&conn, "session"));
    }
    for project in super::subdirs(&root.join("storage/session")) {
        for e in super::entries(&project) {
            if let Some(s) = from_json(&e.path(), root).filter(|s| !known.contains(&s.id)) {
                add(s);
            }
        }
    }
    let memory = super::memory([root.join("files").join("memory")]);
    by_id.into_values().map(|s| Session { memory: memory.clone(), ..s }).collect()
}

/// Every session a table has, listed or not.
fn ids(conn: &rusqlite::Connection, table: &str) -> HashSet<String> {
    super::query(conn, &format!("select id from {table}"), |row| Ok(Some(row.get::<_, String>(0)?)))
        .into_iter()
        .collect()
}

fn from_table(conn: &rusqlite::Connection, table: &str, root: &Path, db: &Path) -> Vec<Session> {
    let cols = super::columns(conn, table);
    let has = |c: &str| cols.iter().any(|x| x == c);
    if !["id", "directory", "time_updated"].iter().all(|c| has(c)) {
        return Vec::new();
    }
    let mut filters = Vec::new();
    if has("parent_id") {
        filters.push("parent_id is null");
    }
    if has("time_archived") {
        filters.push("time_archived is null");
    }
    let sql = format!(
        "select id, directory, {title}, {created}, time_updated from {table} {filter}",
        title = if has("title") { "title" } else { "''" },
        created = if has("time_created") { "time_created" } else { "null" },
        filter = if filters.is_empty() { String::new() } else { format!("where {}", filters.join(" and ")) },
    );
    super::query(conn, &sql, |row| {
        let id: String = row.get(0)?;
        let dir: String = row.get(1)?;
        let title = row.get::<_, Option<String>>(2)?.unwrap_or_default();
        let created = row.get::<_, Option<i64>>(3)?.and_then(util::epoch);
        let updated = row.get::<_, Option<i64>>(4)?.and_then(util::epoch);
        Ok(updated.map(|updated| {
            let mut s = Session::new(Agent::Opencode, id, updated, root.to_path_buf()).title(&title);
            s.cwd = Some(PathBuf::from(dir));
            s.created = created;
            s.transcript = Some(Transcript::Opencode(db.to_path_buf()));
            s
        }))
    })
}

fn from_json(path: &Path, root: &Path) -> Option<Session> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Info {
        id: String,
        directory: Option<String>,
        #[serde(alias = "parentID")]
        parent_id: Option<String>,
        title: Option<String>,
        time: Option<Times>,
    }
    #[derive(serde::Deserialize)]
    struct Times {
        created: Option<i64>,
        updated: Option<i64>,
        archived: Option<i64>,
    }
    if path.extension().is_none_or(|e| e != "json") {
        return None;
    }
    let info: Info = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let time = info.time.unwrap_or(Times { created: None, updated: None, archived: None });
    if info.parent_id.is_some() || time.archived.is_some() {
        return None;
    }
    let updated = time.updated.and_then(util::epoch).or_else(|| util::mtime(path))?;
    let messages = root.join("storage/message").join(&info.id);
    let state = if messages.is_dir() { messages } else { path.parent()?.to_path_buf() };
    let mut s = Session::new(Agent::Opencode, info.id, updated, state).title(info.title.as_deref().unwrap_or_default());
    s.cwd = info.directory.map(PathBuf::from);
    s.created = time.created.and_then(util::epoch);
    Some(s)
}
