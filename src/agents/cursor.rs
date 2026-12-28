//! Cursor's CLI agent keeps each chat in ~/.cursor/chats/<hash of cwd>/<chat id>/, with its
//! details in meta.json, or in older versions only in the store.db there. A readable transcript
//! of each is in ~/.cursor/projects/<project>/agent-transcripts/<chat id>/<chat id>.jsonl.
//! What it remembers is in files/memory/ in its agent stores: one for the chat, named with its
//! ID, and one for the user.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::{Location, each};
use crate::session::{Agent, Session, Transcript};
use crate::util::{self, env_dir};

pub fn root() -> PathBuf {
    env_dir("CURSOR_CONFIG_DIR")
        .or_else(|| env_dir("XDG_CONFIG_HOME").map(|x| x.join("cursor")))
        .unwrap_or_else(|| util::home().join(".cursor"))
}

pub fn locations() -> Vec<Location> {
    vec![Location::new("chats", root().join("chats"))]
}

/// Where the transcripts are, which CURSOR_CONFIG_DIR doesn't move.
fn data_root() -> PathBuf {
    env_dir("CURSOR_DATA_DIR").unwrap_or_else(|| util::home().join(".cursor"))
}

/// Where the agent stores are.
fn stores() -> PathBuf {
    let base = env_dir("CURSOR_AGENT_STORE_DIR").unwrap_or_else(|| {
        if cfg!(target_os = "macos") {
            util::home().join("Library/Application Support/Cursor/AgentStores")
        } else if cfg!(windows) {
            let local = env_dir("LOCALAPPDATA").unwrap_or_else(|| util::home().join("AppData").join("Local"));
            local.join("Cursor").join("AgentStores")
        } else {
            let state = env_dir("XDG_STATE_HOME").unwrap_or_else(|| util::home().join(".local/state"));
            state.join("cursor").join("agent-stores")
        }
    });
    base.join("cursor_agent_stores")
}

/// Whether an agent store is a user's: u<number>, or t<number>-u<number> in a team.
fn is_users(store: &Path) -> bool {
    let name = store.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let user = name.strip_prefix('t').and_then(|t| t.split_once('-')).map_or(name, |(_, user)| user);
    user.strip_prefix('u').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

pub fn scan() -> Vec<Session> {
    scan_in(&root(), &data_root(), &stores())
}

pub fn scan_in(root: &Path, data: &Path, stores: &Path) -> Vec<Session> {
    let chats: Vec<PathBuf> = super::subdirs(&root.join("chats")).iter().flat_map(|d| super::subdirs(d)).collect();
    let mut transcripts = HashMap::new();
    for project in super::subdirs(&data.join("projects")) {
        for chat in super::subdirs(&project.join("agent-transcripts")) {
            let Some(id) = chat.file_name().and_then(|n| n.to_str()).map(String::from) else { continue };
            let file = chat.join(format!("{id}.jsonl"));
            if file.is_file() {
                transcripts.insert(id, file);
            }
        }
    }
    let mut sessions = each(&chats, |dir| read(dir));
    let memory_of = |store: &Path| store.join("files").join("memory");
    let users = super::subdirs(stores).iter().filter(|s| is_users(s)).map(|s| memory_of(s)).collect();
    let users = super::memory(super::newest_first(users));
    for s in &mut sessions {
        s.transcript = transcripts.remove(&s.id).map(Transcript::File);
        s.memory = super::memory([memory_of(&stores.join(&s.id))]).or_else(|| users.clone());
    }
    sessions
}

fn read(dir: &Path) -> Option<Session> {
    let id = dir.file_name()?.to_str()?;
    if let Some(meta) = util::read_json(&dir.join("meta.json")) {
        // As Cursor does, leave out subagents and chats with nothing in them.
        let flag = |k: &str| meta.get(k).and_then(|v| v.as_bool());
        if flag("isSubagent") == Some(true) || flag("hasConversation") != Some(true) {
            return None;
        }
        let updated = meta.get("updatedAtMs").and_then(util::json_time).or_else(|| util::mtime(dir))?;
        let mut s = Session::new(Agent::Cursor, id, updated, dir.to_path_buf())
            .title(util::str_of(&meta, "title").unwrap_or_default());
        s.created = meta.get("createdAtMs").and_then(util::json_time);
        s.cwd = util::str_of(&meta, "cwd").map(PathBuf::from);
        return Some(s);
    }
    let store = dir.join("store.db");
    let conn = super::open_db(&store)?;
    let value: String = conn.query_row("select value from meta where key = '0'", [], |r| r.get(0)).ok()?;
    let meta: serde_json::Value = serde_json::from_slice(&hex(&value)?).ok()?;
    let empty = util::str_of(&meta, "latestRootBlobId").is_none_or(str::is_empty);
    if empty || meta.get("subagentInfo").is_some_and(|v| !v.is_null()) {
        return None;
    }
    let mut s = Session::new(Agent::Cursor, id, util::mtime(&store)?, dir.to_path_buf())
        .title(util::str_of(&meta, "name").filter(|n| *n != "New Agent").unwrap_or_default());
    s.created = meta.get("createdAt").and_then(util::json_time);
    Some(s)
}

fn hex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    s.len()
        .is_multiple_of(2)
        .then(|| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect())
        .flatten()
}

#[cfg(test)]
mod tests {
    #[test]
    fn user_stores() {
        let is_users = |name: &str| super::is_users(std::path::Path::new(name));
        assert!(is_users("u12") && is_users("t3-u12"));
        assert!(!is_users("t3") && !is_users("u") && !is_users("store-u12"));
        assert!(!is_users("c9358548-a3cb-4033-852a-5d2732d0ad3d"));
    }

    #[test]
    fn hex() {
        assert_eq!(super::hex("7b7d"), Some(b"{}".to_vec()));
        assert_eq!(super::hex("7b7"), None);
        assert_eq!(super::hex("zz"), None);
    }
}
