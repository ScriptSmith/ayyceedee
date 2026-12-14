//! Factory's Droid keeps each session in ~/.factory/sessions/<project>/<id>.jsonl, which starts
//! with a session_start record, and its settings in <id>.settings.json next to it.

use std::path::{Path, PathBuf};

use super::{Location, each};
use crate::session::{Agent, Session, Transcript};
use crate::util::{self, env_dir};

pub fn sessions_dir() -> PathBuf {
    env_dir("FACTORY_SESSIONS_HOME")
        .or_else(|| env_dir("FACTORY_HOME_OVERRIDE"))
        .unwrap_or_else(util::home)
        .join(".factory")
        .join("sessions")
}

pub fn locations() -> Vec<Location> {
    vec![Location::new("sessions", sessions_dir())]
}

pub fn scan() -> Vec<Session> {
    scan_in(&sessions_dir())
}

pub fn scan_in(dir: &Path) -> Vec<Session> {
    let mut files = jsonl_files(dir);
    // Side chats from /btw are kept in btw/, apart from the sessions.
    for project in super::subdirs(dir).into_iter().filter(|p| !p.ends_with("btw")) {
        files.extend(jsonl_files(&project));
    }
    each(&files, |p| read(p))
}

fn jsonl_files(dir: &Path) -> Vec<PathBuf> {
    super::entries(dir)
        .into_iter()
        .map(|e| e.path())
        .filter(|p| {
            p.extension().is_some_and(|x| x == "jsonl")
                && p.file_stem().and_then(|s| s.to_str()).is_some_and(util::is_uuid)
        })
        .collect()
}

fn read(path: &Path) -> Option<Session> {
    let head = util::read_head(path, 1 << 20).ok()?;
    let start = util::first_json(&head)?;
    // Droid lists forks, which have a parent, but not the subagents a session calls.
    if util::str_of(&start, "type") != Some("session_start") || util::str_of(&start, "callingSessionId").is_some() {
        return None;
    }
    let id = util::str_of(&start, "id").or_else(|| path.file_stem()?.to_str())?;
    let settings = util::read_json(&path.with_extension("settings.json"));
    if settings.as_ref().is_some_and(|s| s.get("archivedAt").is_some_and(|a| !a.is_null())) {
        return None;
    }
    let title = ["title", "sessionTitle"]
        .iter()
        .find_map(|k| util::str_of(&start, k).filter(|t| !t.is_empty()).map(String::from))
        .or_else(|| util::first_user_text(&head))
        .unwrap_or_default();
    let mut s = Session::new(Agent::Droid, id, util::mtime(path)?, path.parent()?.to_path_buf()).title(&title);
    s.cwd = util::str_of(&start, "cwd").map(PathBuf::from);
    s.created = util::json_str_field(&head, "timestamp").and_then(|t| util::rfc3339(&t));
    s.transcript = Some(Transcript::File(path.to_path_buf()));
    Some(s)
}
