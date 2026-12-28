//! Qwen Code keeps each session in ~/.qwen/projects/<project>/chats/<id>.jsonl, with sidecar
//! files such as <id>.title.json next to it. What it remembers of a project is in
//! ~/.qwen/projects/<project>-<hash>/memory, and of all of them in ~/.qwen/memories.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::{Location, each};
use crate::session::{Agent, Session, Transcript};
use crate::util::{self, env_dir};

const HEAD: u64 = 1 << 20;
const TAIL: u64 = 1 << 20;

pub fn root() -> PathBuf {
    env_dir("QWEN_HOME").unwrap_or_else(|| util::home().join(".qwen"))
}

/// Where sessions go, which QWEN_RUNTIME_DIR can move away from the rest.
pub fn runtime() -> PathBuf {
    env_dir("QWEN_RUNTIME_DIR").unwrap_or_else(root)
}

pub fn locations() -> Vec<Location> {
    vec![Location::new("projects", runtime().join("projects"))]
}

pub fn scan() -> Vec<Session> {
    scan_in(&runtime())
}

pub fn scan_in(runtime: &Path) -> Vec<Session> {
    let mut files = Vec::new();
    for project in super::subdirs(&runtime.join("projects")) {
        for e in super::entries(&project.join("chats")) {
            let path = e.path();
            // Not sidecars such as <id>.ledger.jsonl.
            let id = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".jsonl"));
            if id.is_some_and(|id| id.len() >= 32 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')) {
                files.push(path);
            }
        }
    }
    each(&files, |p| read(p, runtime))
}

fn read(path: &Path, runtime: &Path) -> Option<Session> {
    let id = path.file_stem()?.to_str()?;
    let chats = path.parent()?;
    let sidecar = |kind: &str| util::read_json(&chats.join(format!("{id}.{kind}.json")));

    let recency = sidecar("recency").and_then(|r| r.get("recencyAt").and_then(util::json_time));
    let updated = util::mtime(path).into_iter().chain(recency).max()?;
    let head = util::read_head(path, HEAD).ok()?;
    let first = util::first_json(&head);

    let (tail, _) = util::read_tail(path, TAIL).ok()?;
    let custom = tail
        .split(|&b| b == b'\n')
        .rev()
        .filter(|l| memchr::memmem::find(l, b"\"custom_title\"").is_some())
        .filter_map(|l| serde_json::from_slice::<serde_json::Value>(l).ok())
        .find_map(|v| util::str_of(v.get("systemPayload")?, "customTitle").map(String::from));
    let title = custom
        .or_else(|| sidecar("title").and_then(|t| util::str_of(&t, "displayName").map(String::from)))
        .or_else(|| util::first_user_text(&head))
        .unwrap_or_default();

    let mut s = Session::new(Agent::Qwen, id, updated, chats.to_path_buf()).title(&title);
    s.cwd = first.as_ref().and_then(|f| util::str_of(f, "cwd")).map(PathBuf::from);
    s.created = first.as_ref().and_then(|f| f.get("timestamp")).and_then(util::json_time);
    s.transcript = Some(Transcript::File(path.to_path_buf()));
    s.memory = memory(runtime, chats.parent()?, s.cwd.as_deref());
    Some(s)
}

/// Where Qwen Code keeps its memory: in a directory of the project's own, in the project with
/// QWEN_CODE_MEMORY_LOCAL, beside the chats in older versions, or for all projects.
fn memory(runtime: &Path, project_dir: &Path, cwd: Option<&Path>) -> Option<PathBuf> {
    // A session in a worktree records that as its directory, and is kept with the project's.
    let name = project_dir.file_name()?.to_str()?;
    let root = cwd.and_then(|cwd| cwd.ancestors().find(|d| dashed(d) == name));
    let own = root.map(|root| runtime.join("projects").join(project_key(root)).join("memory"));
    let local = root.map(|root| root.join(".qwen").join("memory"));
    super::memory(own.into_iter().chain(local).chain([project_dir.join("memory"), runtime.join("memories")]))
}

fn dashed(path: &Path) -> String {
    util::dashed(&normal(path))
}

/// The name of a project's memory directory: its path with dashes, cut to 120 characters, and
/// the start of the path's SHA-256, since different paths can be the same with dashes.
fn project_key(root: &Path) -> String {
    let digest = Sha256::digest(normal(root).to_string_lossy().as_bytes());
    let hash: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();
    let mut key = dashed(root);
    key.truncate(120);
    format!("{key}-{hash}")
}

/// Qwen Code takes paths in lower case on Windows.
fn normal(path: &Path) -> PathBuf {
    if cfg!(windows) { path.to_string_lossy().to_lowercase().into() } else { path.to_path_buf() }
}
