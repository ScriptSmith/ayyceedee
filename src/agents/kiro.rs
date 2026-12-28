//! Kiro CLI keeps each session in ~/.kiro/sessions/<workspace hash>/<id>/, with its details in
//! session.json, and in older versions as ~/.kiro/sessions/cli/<id>.json. What it remembers of
//! all projects is in ~/.kiro/memories, or in ~/.kiro/identities/<user>/memories when it syncs
//! that with the user's account.

use std::path::{Path, PathBuf};

use super::{Location, each};
use crate::session::{Agent, Session, Transcript};
use crate::util::{self, env_dir};

pub fn home() -> PathBuf {
    env_dir("KIRO_HOME").unwrap_or_else(|| util::home().join(".kiro"))
}

pub fn locations() -> Vec<Location> {
    vec![Location::new("sessions", home().join("sessions"))]
}

pub fn scan() -> Vec<Session> {
    scan_in(&home())
}

pub fn scan_in(home: &Path) -> Vec<Session> {
    let mut found: Vec<PathBuf> = Vec::new();
    for bucket in super::subdirs(&home.join("sessions")) {
        if bucket.file_name().is_some_and(|n| n == "cli") {
            found.extend(
                super::entries(&bucket)
                    .into_iter()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|x| x == "json")),
            );
        } else {
            found.extend(super::subdirs(&bucket).into_iter().map(|d| d.join("session.json")));
        }
    }
    let mut memories = vec![home.join("memories")];
    memories.extend(super::subdirs(&home.join("identities")).iter().map(|user| user.join("memories")));
    // Turning syncing on or off leaves the other's behind.
    let memory = super::memory(super::newest_first(memories));
    each(&found, |p| read(p)).into_iter().map(|s| Session { memory: memory.clone(), ..s }).collect()
}

fn read(path: &Path) -> Option<Session> {
    let v = util::read_json(path)?;
    let get = |keys: &[&str]| keys.iter().find_map(|k| v.get(*k).filter(|x| !x.is_null()));
    if get(&["parentSessionId", "parent_session_id"]).is_some() {
        return None;
    }
    let new_layout = path.file_name().is_some_and(|n| n == "session.json");
    let state = path.parent()?.to_path_buf();
    let id = get(&["id", "session_id"]).and_then(|i| i.as_str()).map(String::from).or_else(|| {
        if new_layout {
            path.parent()?.file_name()?.to_str().map(String::from)
        } else {
            path.file_stem()?.to_str().map(String::from)
        }
    })?;
    let updated =
        get(&["lastModifiedAt", "updated_at", "updatedAt"]).and_then(util::json_time).or_else(|| util::mtime(path))?;
    let title = get(&["title"]).and_then(|t| t.as_str()).unwrap_or_default();
    let mut s = Session::new(Agent::Kiro, id, updated, state).title(title);
    s.created = get(&["createdAt", "created_at"]).and_then(util::json_time);
    s.cwd = get(&["workspacePaths"])
        .and_then(|w| w.get(0))
        .or_else(|| get(&["cwd"]))
        .and_then(|c| c.as_str())
        .map(PathBuf::from);
    let messages = if new_layout { path.with_file_name("messages.jsonl") } else { path.with_extension("jsonl") };
    s.transcript = messages.is_file().then_some(Transcript::File(messages));
    Some(s)
}
