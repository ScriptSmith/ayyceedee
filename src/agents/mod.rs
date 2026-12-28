//! Finding each agent's sessions on this machine.

pub mod claude;
pub mod codex;
pub mod copilot;
pub mod crush;
pub mod cursor;
pub mod droid;
pub mod gemini;
pub mod goose;
pub mod kiro;
pub mod opencode;
pub mod pi;
pub mod qwen;

#[cfg(test)]
mod fixtures;

use std::fs::DirEntry;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use rusqlite::{Connection, OpenFlags, Row};

use crate::session::{Agent, Session};
use crate::util;

/// A place where an agent keeps sessions, for `acd agents`.
pub struct Location {
    pub what: &'static str,
    pub path: PathBuf,
}

impl Location {
    pub fn new(what: &'static str, path: PathBuf) -> Location {
        Location { what, path }
    }
}

pub fn locations(agent: Agent) -> Vec<Location> {
    match agent {
        Agent::Claude => claude::locations(),
        Agent::Codex => codex::locations(),
        Agent::Copilot => copilot::locations(),
        Agent::Opencode => opencode::locations(),
        Agent::Gemini => gemini::locations(),
        Agent::Qwen => qwen::locations(),
        Agent::Goose => goose::locations(),
        Agent::Cursor => cursor::locations(),
        Agent::Crush => crush::locations(),
        Agent::Droid => droid::locations(),
        Agent::Pi => pi::locations(),
        Agent::Kiro => kiro::locations(),
    }
}

pub fn scan(agent: Agent) -> Vec<Session> {
    match agent {
        Agent::Claude => claude::scan(),
        Agent::Codex => codex::scan(),
        Agent::Copilot => copilot::scan(),
        Agent::Opencode => opencode::scan(),
        Agent::Gemini => gemini::scan(),
        Agent::Qwen => qwen::scan(),
        Agent::Goose => goose::scan(),
        Agent::Cursor => cursor::scan(),
        Agent::Crush => crush::scan(),
        Agent::Droid => droid::scan(),
        Agent::Pi => pi::scan(),
        Agent::Kiro => kiro::scan(),
    }
}

/// The sessions of these agents, newest first.
pub fn scan_all(agents: &[Agent]) -> Vec<Session> {
    let mut sessions: Vec<Session> = std::thread::scope(|scope| {
        let handles: Vec<_> = agents.iter().map(|&a| scope.spawn(move || scan(a))).collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    sessions.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.id.cmp(&b.id)));
    sessions
}

/// `f` applied to each item on a few threads, keeping the results that are Some.
pub fn each<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> Option<R> + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8).min(items.len());
    if threads <= 1 {
        return items.iter().filter_map(&f).collect();
    }
    let next = AtomicUsize::new(0);
    let out = Mutex::new(Vec::with_capacity(items.len()));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let mut mine = Vec::new();
                while let Some(item) = items.get(next.fetch_add(1, Ordering::Relaxed)) {
                    mine.extend(f(item));
                }
                out.lock().unwrap().extend(mine);
            });
        }
    });
    out.into_inner().unwrap()
}

pub fn entries(dir: &Path) -> Vec<DirEntry> {
    std::fs::read_dir(dir).map(|d| d.flatten().collect()).unwrap_or_default()
}

pub fn subdirs(dir: &Path) -> Vec<PathBuf> {
    entries(dir).into_iter().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect()
}

/// The first of these memory directories with a file in it, since agents make them before they
/// have anything to remember. Hidden files are records of their own, such as locks.
pub fn memory(dirs: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    dirs.into_iter().find(|d| has_files(d))
}

fn has_files(dir: &Path) -> bool {
    entries(dir).iter().any(|e| {
        let hidden = e.file_name().as_encoded_bytes().starts_with(b".");
        !hidden && (!e.file_type().is_ok_and(|t| t.is_dir()) || has_files(&e.path()))
    })
}

/// These directories, the last changed first.
pub fn newest_first(mut dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    dirs.sort_by_key(|d| std::cmp::Reverse(util::mtime(d)));
    dirs
}

/// A read-only connection to an agent's database, which the agent may be writing to.
pub fn open_db(path: &Path) -> Option<Connection> {
    if !path.is_file() {
        return None;
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(path, flags).ok()?;
    conn.busy_timeout(std::time::Duration::from_secs(2)).ok()?;
    Some(conn)
}

pub fn columns(conn: &Connection, table: &str) -> Vec<String> {
    let Ok(mut stmt) = conn.prepare(&format!("pragma table_info(\"{table}\")")) else { return Vec::new() };
    stmt.query_map([], |row| row.get::<_, String>(1)).map(|rows| rows.flatten().collect()).unwrap_or_default()
}

/// The rows of a query, keeping those that `f` makes Some, and none if the query fails.
pub fn query<T>(conn: &Connection, sql: &str, f: impl FnMut(&Row) -> rusqlite::Result<Option<T>>) -> Vec<T> {
    let Ok(mut stmt) = conn.prepare(sql) else { return Vec::new() };
    stmt.query_map([], f).map(|rows| rows.flatten().flatten().collect()).unwrap_or_default()
}
