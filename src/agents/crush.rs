//! Crush keeps each project's sessions in its own database, usually <project>/.crush/crush.db,
//! and lists the projects in ~/.local/share/crush/projects.json.

use std::path::{Path, PathBuf};

use super::Location;
use crate::session::{Agent, Session, Transcript};
use crate::util::{self, env_dir};

pub fn global() -> PathBuf {
    if let Some(dir) = env_dir("CRUSH_GLOBAL_DATA").or_else(|| env_dir("XDG_DATA_HOME").map(|x| x.join("crush"))) {
        return dir;
    }
    #[cfg(windows)]
    if let Some(local) = env_dir("LOCALAPPDATA") {
        return local.join("crush");
    }
    util::home().join(".local/share/crush")
}

pub fn locations() -> Vec<Location> {
    vec![Location::new("projects", global().join("projects.json"))]
}

pub fn scan() -> Vec<Session> {
    scan_in(&global())
}

pub fn scan_in(global: &Path) -> Vec<Session> {
    let registry = util::read_json(&global.join("projects.json"));
    let projects =
        registry.as_ref().and_then(|r| r.get("projects")).and_then(|p| p.as_array()).cloned().unwrap_or_default();
    let mut sessions = Vec::new();
    // Projects in one repository can share the .crush nearest them.
    let mut seen = std::collections::HashSet::new();
    for project in projects {
        let Some(path) = util::str_of(&project, "path").map(PathBuf::from) else { continue };
        let data = util::str_of(&project, "data_dir").map_or_else(|| path.join(".crush"), |d| path.join(d));
        if seen.insert(data.canonicalize().unwrap_or_else(|_| data.clone())) {
            sessions.extend(from_db(&data, &path));
        }
    }
    sessions
}

fn from_db(data: &Path, project: &Path) -> Vec<Session> {
    let Some(conn) = super::open_db(&data.join("crush.db")) else { return Vec::new() };
    let cols = super::columns(&conn, "sessions");
    let has = |c: &str| cols.iter().any(|x| x == c);
    if !["id", "updated_at"].iter().all(|c| has(c)) {
        return Vec::new();
    }
    let sql = format!(
        "select id, {title}, {created}, updated_at from sessions {filter}",
        title = if has("title") { "title" } else { "''" },
        created = if has("created_at") { "created_at" } else { "null" },
        filter = if has("parent_session_id") { "where parent_session_id is null" } else { "" },
    );
    super::query(&conn, &sql, |row| {
        let id: String = row.get(0)?;
        let title = row.get::<_, Option<String>>(1)?.unwrap_or_default();
        let created = row.get::<_, Option<i64>>(2)?.and_then(util::epoch);
        let Some(updated) = row.get::<_, Option<i64>>(3)?.and_then(util::epoch) else { return Ok(None) };
        let mut s = Session::new(Agent::Crush, id, updated, data.to_path_buf()).title(&title);
        s.cwd = Some(project.to_path_buf());
        s.created = created;
        s.transcript = Some(Transcript::Crush(data.join("crush.db")));
        Ok(Some(s))
    })
}
