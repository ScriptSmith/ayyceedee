//! Pi keeps each session in ~/.pi/agent/sessions/--<cwd>--/<time>_<id>.jsonl, which starts with
//! a session record.

use std::path::{Path, PathBuf};

use super::{Location, each};
use crate::session::{Agent, Session, Transcript};
use crate::util::{self, env_dir};

pub fn sessions_dir() -> PathBuf {
    env_dir("PI_CODING_AGENT_SESSION_DIR").unwrap_or_else(|| {
        env_dir("PI_CODING_AGENT_DIR").unwrap_or_else(|| util::home().join(".pi").join("agent")).join("sessions")
    })
}

pub fn locations() -> Vec<Location> {
    vec![Location::new("sessions", sessions_dir())]
}

pub fn scan() -> Vec<Session> {
    scan_in(&sessions_dir())
}

pub fn scan_in(dir: &Path) -> Vec<Session> {
    let jsonl = |d: &Path| -> Vec<PathBuf> {
        super::entries(d)
            .into_iter()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
            .collect()
    };
    let mut files = jsonl(dir);
    for project in super::subdirs(dir) {
        files.extend(jsonl(&project));
    }
    each(&files, |p| read(p))
}

fn read(path: &Path) -> Option<Session> {
    let head = util::read_head(path, 1 << 20).ok()?;
    let header = util::first_json(&head)?;
    if util::str_of(&header, "type") != Some("session") {
        return None;
    }
    let id = util::str_of(&header, "id")?;
    let (tail, _) = util::read_tail(path, 1 << 20).ok()?;
    let name = util::lines_starting(&tail, b"{\"type\":\"session_info\"")
        .filter_map(|l| serde_json::from_slice::<serde_json::Value>(l).ok())
        .filter_map(|v| util::str_of(&v, "name").map(String::from))
        .last();
    let title = name.or_else(|| util::first_user_text(&head)).unwrap_or_default();
    let mut s = Session::new(Agent::Pi, id, util::mtime(path)?, path.parent()?.to_path_buf()).title(&title);
    s.cwd = util::str_of(&header, "cwd").map(PathBuf::from);
    s.created = header.get("timestamp").and_then(util::json_time);
    s.transcript = Some(Transcript::File(path.to_path_buf()));
    Some(s)
}
