//! GitHub Copilot CLI keeps each session in ~/.copilot/session-state/<id>/, with its details in
//! workspace.yaml and a files/ directory for what it makes.

use std::path::{Path, PathBuf};

use super::{Location, each};
use crate::session::{Agent, Running, Session, Transcript};
use crate::util::{self, env_dir};

/// Enough of events.jsonl to find the first prompt in.
const HEAD: u64 = 256 * 1024;

pub fn root() -> PathBuf {
    env_dir("COPILOT_HOME").unwrap_or_else(|| util::home().join(".copilot")).join("session-state")
}

pub fn locations() -> Vec<Location> {
    vec![Location::new("sessions", root())]
}

pub fn scan() -> Vec<Session> {
    scan_in(&root())
}

pub fn scan_in(root: &Path) -> Vec<Session> {
    let dirs: Vec<PathBuf> = super::subdirs(root)
        .into_iter()
        .filter(|d| d.file_name().and_then(|n| n.to_str()).is_some_and(util::is_uuid))
        .collect();
    each(&dirs, |dir| read(dir))
}

fn read(dir: &Path) -> Option<Session> {
    let id = dir.file_name()?.to_str()?;
    let workspace = dir.join("workspace.yaml");
    let fields = std::fs::read_to_string(&workspace).map(|t| util::yaml_scalars(&t)).unwrap_or_default();
    let get = |k: &str| fields.iter().find(|(key, v)| key == k && !v.trim().is_empty()).map(|(_, v)| v.as_str());

    // Not the directory's own time, which changes when acd makes files/ in it.
    let updated = [workspace, dir.join("events.jsonl")]
        .iter()
        .filter_map(|p| util::mtime(p))
        .chain(get("updated_at").and_then(util::rfc3339))
        .max()
        .or_else(|| util::mtime(dir))?;
    let mut session = Session::new(Agent::Copilot, id, updated, dir.to_path_buf())
        .title(get("name").or(get("summary")).unwrap_or_default());
    session.cwd = get("cwd").map(PathBuf::from);
    session.created = get("created_at").and_then(util::rfc3339);
    let files = dir.join("files");
    let events = dir.join("events.jsonl");
    if session.title.is_empty() {
        let prompt = util::read_head(&events, HEAD)
            .ok()
            .and_then(|head| util::json_str_after(&head, "\"type\":\"user.message\",\"data\":{\"content\":\""));
        session = session.title(&prompt.unwrap_or_default());
    }
    // Sessions that were opened and closed before anything was asked have no title or files.
    if session.title.is_empty() && std::fs::read_dir(&files).map_or(true, |mut d| d.next().is_none()) {
        return None;
    }
    session.files = Some(files);
    session.transcript = events.is_file().then_some(Transcript::File(events));
    // While a session is open, the process that has it keeps an inuse.<pid>.lock in its
    // directory.
    let open = super::entries(dir).iter().any(|e| {
        let name = e.file_name();
        let pid = name.to_str().and_then(|n| n.strip_prefix("inuse.")?.strip_suffix(".lock")?.parse().ok());
        pid.is_some_and(|pid| util::running(pid, None))
    });
    session.running = open.then_some(Running::Open);
    Some(session)
}
