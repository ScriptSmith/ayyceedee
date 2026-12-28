//! Gemini CLI gives each project a directory, ~/.gemini/tmp/<slug>/, whose .project_root holds
//! the project's path. Sessions are chats/session-<time>-<id>.jsonl in it (.json in older
//! versions), and each session has its own directory, <slug>/<session id>/, for its plans,
//! tasks and tracker. What it remembers of the project is in <slug>/memory/.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::{Location, each};
use crate::session::{Agent, Session, Transcript};
use crate::util::{self, env_dir};

pub fn root() -> PathBuf {
    env_dir("GEMINI_CLI_HOME").unwrap_or_else(util::home).join(".gemini")
}

pub fn locations() -> Vec<Location> {
    vec![Location::new("projects", root().join("tmp"))]
}

pub fn scan() -> Vec<Session> {
    scan_in(&root())
}

pub fn scan_in(root: &Path) -> Vec<Session> {
    let known = known_projects(root);
    let mut files = Vec::new();
    for project in super::subdirs(&root.join("tmp")) {
        let cwd = project_root(&project, &known);
        for e in super::entries(&project.join("chats")) {
            let path = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("session-") && (name.ends_with(".jsonl") || name.ends_with(".json")) {
                files.push((path, project.clone(), cwd.clone()));
            }
        }
    }
    // Resuming an old .json session writes a .jsonl with the same ID beside it.
    let mut by_id: HashMap<String, Session> = HashMap::new();
    for s in each(&files, |(path, project, cwd)| read(path, project, cwd.clone())) {
        if by_id.get(&s.id).is_none_or(|old| old.updated < s.updated) {
            by_id.insert(s.id.clone(), s);
        }
    }
    by_id.into_values().collect()
}

/// The paths in ~/.gemini/projects.json, by slug and by the SHA-256 that names older project
/// directories.
fn known_projects(root: &Path) -> HashMap<String, PathBuf> {
    let mut known = HashMap::new();
    let projects = util::read_json(&root.join("projects.json"));
    if let Some(map) = projects.as_ref().and_then(|p| p.get("projects")).and_then(|p| p.as_object()) {
        for (path, slug) in map {
            let hash: String = Sha256::digest(path.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
            known.insert(hash, PathBuf::from(path));
            if let Some(slug) = slug.as_str() {
                known.insert(slug.to_string(), PathBuf::from(path));
            }
        }
    }
    known
}

fn project_root(project: &Path, known: &HashMap<String, PathBuf>) -> Option<PathBuf> {
    if let Ok(text) = std::fs::read_to_string(project.join(".project_root")) {
        let path = text.trim_end_matches(['\n', '\r']);
        if !path.is_empty() {
            return Some(PathBuf::from(path));
        }
    }
    known.get(project.file_name()?.to_str()?).cloned()
}

fn read(path: &Path, project: &Path, cwd: Option<PathBuf>) -> Option<Session> {
    let text = std::fs::read(path).ok()?;
    let mut meta = serde_json::Map::new();
    let mut prompt = None;
    if path.extension().is_some_and(|e| e == "json") {
        let whole: serde_json::Value = serde_json::from_slice(&text).ok()?;
        prompt = whole.get("messages").and_then(|m| m.as_array()).and_then(|m| m.iter().find_map(util::user_text));
        meta = whole.as_object()?.clone();
    } else {
        for (i, line) in text.split(|&b| b == b'\n').enumerate() {
            let Ok(serde_json::Value::Object(record)) = serde_json::from_slice(line) else { continue };
            if i == 0 {
                meta = record;
            } else if let Some(serde_json::Value::Object(set)) = record.get("$set") {
                meta.extend(set.clone());
            } else if prompt.is_none() {
                prompt = util::user_text(&serde_json::Value::Object(record));
            }
        }
    }
    let meta = serde_json::Value::Object(meta);
    if util::str_of(&meta, "kind") == Some("subagent") {
        return None;
    }
    let id = util::str_of(&meta, "sessionId")?;
    let updated = meta.get("lastUpdated").and_then(util::json_time).into_iter().chain(util::mtime(path)).max()?;
    let title = util::str_of(&meta, "summary").map(String::from).or(prompt).unwrap_or_default();
    let mut s = Session::new(Agent::Gemini, id, updated, project.to_path_buf()).title(&title);
    s.created = meta.get("startTime").and_then(util::json_time);
    s.cwd = cwd;
    s.files = Some(project.join(id));
    s.memory = super::memory([project.join("memory")]);
    s.transcript = Some(Transcript::File(path.to_path_buf()));
    Some(s)
}
