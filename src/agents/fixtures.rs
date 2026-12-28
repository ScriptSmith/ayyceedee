//! Each agent's scanner run on a small copy of the files that agent writes.

use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::*;
use crate::session::{Dest, Session};
use crate::util;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("acd-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    fn write(&self, rel: &str, content: &str) -> PathBuf {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        path
    }

    fn db(&self, rel: &str, sql: &str) {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        Connection::open(&path).unwrap().execute_batch(sql).unwrap();
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn by_id<'a>(sessions: &'a [Session], id: &str) -> &'a Session {
    sessions.iter().find(|s| s.id == id).unwrap_or_else(|| panic!("no session {id} in {sessions:#?}"))
}

fn ts(s: &str) -> jiff::Timestamp {
    s.parse().unwrap()
}

#[test]
fn claude() {
    let d = Dir::new("claude");
    let (config, tmp) = (d.0.join("config"), d.0.join("tmp"));
    let new_id = "c9358548-a3cb-4033-852a-5d2732d0ad3d";
    let old_id = "11111111-2222-4333-8444-555555555555";
    d.write(
        &format!("config/projects/-work-acd/{new_id}.jsonl"),
        "{\"type\":\"mode\"}\n{\"cwd\":\"/work/acd\",\"timestamp\":\"2026-12-14T02:00:00Z\",\"type\":\"user\"}\n\
         {\"type\":\"ai-title\",\"aiTitle\":\"Old\"}\n{\"type\":\"ai-title\",\"aiTitle\":\"Rust CLI\"}\n",
    );
    d.write(&format!("config/projects/-work-acd/{old_id}.jsonl"), "{\"cwd\":\"/work/acd\"}\n");
    let moved = "22222222-2222-4333-8444-555555555555";
    d.write(
        &format!("config/projects/-work-new/{moved}.jsonl"),
        "{\"cwd\":\"/work/old\",\"type\":\"user\"}\n{\"type\":\"relocated\",\"relocatedCwd\":\"/work/new\"}\n",
    );
    d.write(
        "config/projects/-work-acd/33333333-2222-4333-8444-555555555555.jsonl",
        "{\"isSidechain\":true,\"cwd\":\"/work/acd\"}\n",
    );
    d.write(&format!("tmp/-work-acd/{old_id}/scratchpad/notes.md"), "x");
    d.write("tmp/s/123456789012/scratchpad/left.txt", "x");
    std::fs::create_dir_all(tmp.join("s/999999999999/scratchpad")).unwrap();
    d.write("config/projects/-work-acd/agent-abc.jsonl", "{}\n");

    // This test's process stands in for Claude Code, at work on one session; the other
    // file's process is long gone.
    let me = std::process::id();
    d.write(
        &format!("config/sessions/{me}.json"),
        &format!("{{\"pid\":{me},\"sessionId\":\"{new_id}\",\"status\":\"busy\"}}"),
    );
    d.write("config/sessions/2.json", &format!("{{\"pid\":2,\"sessionId\":\"{old_id}\",\"status\":\"idle\"}}"));

    let sessions = claude::scan_in(&config, &tmp);
    assert_eq!(sessions.len(), 4, "{sessions:#?}");
    #[cfg(unix)]
    assert_eq!(by_id(&sessions, new_id).running, Some(crate::session::Running::Working));
    assert_eq!(by_id(&sessions, old_id).running, None);
    assert_eq!(by_id(&sessions, moved).cwd.as_deref(), Some(Path::new("/work/new")));
    let new = by_id(&sessions, new_id);
    assert_eq!(new.title, "Rust CLI");
    assert_eq!(new.cwd.as_deref(), Some(Path::new("/work/acd")));
    assert_eq!(new.created, Some(ts("2026-12-14T02:00:00Z")));
    assert_eq!(new.files, Some(tmp.join("s/287403349054/scratchpad")));
    assert_eq!(new.state, config.join("projects/-work-acd"));
    // A session with a scratchpad from before the new layout keeps it.
    let old = by_id(&sessions, old_id);
    assert_eq!(old.files, Some(tmp.join(format!("-work-acd/{old_id}/scratchpad"))));
    assert_eq!(old.title, "");
    // A scratchpad with files and no transcript is listed; an empty one is not.
    let orphan = by_id(&sessions, "123456789012");
    assert_eq!(orphan.title, "(no transcript)");
    assert!(orphan.cwd.is_none());

    // Choosing a session makes its scratchpad, private to this user.
    let made = new.open(Dest::Files).unwrap();
    assert!(made.is_dir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(tmp.join("s/287403349054")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
}

#[test]
fn claude_memory() {
    let d = Dir::new("claude-memory");
    let config = d.0.join("config");
    let (repo, tree) = (d.0.join("repo"), d.0.join("tree"));
    // A repository with a linked worktree beside it, and one of Claude Code's that is gone.
    d.write("repo/.git/worktrees/tree/commondir", "../..\n");
    d.write("tree/.git", &format!("gitdir: {}\n", repo.join(".git/worktrees/tree").display()));
    std::fs::create_dir_all(repo.join("sub")).unwrap();
    let plain = d.0.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let id = |n: u32| format!("{n:08}-2222-4333-8444-555555555555");
    let session = |n: u32, cwd: &Path| {
        let dir = util::dashed(cwd);
        d.write(&format!("config/projects/{dir}/{}.jsonl", id(n)), &serde_json::json!({"cwd": cwd}).to_string());
        config.join("projects").join(dir).join("memory")
    };
    let shared = session(1, &repo);
    session(2, &repo.join("sub"));
    session(3, &tree);
    session(4, &repo.join(".claude/worktrees/gone"));
    let own = session(5, &plain);
    let deleted = session(6, &d.0.join("deleted"));
    let memory = |n: u32| by_id(&claude::scan_in(&config, &d.0.join("tmp")), &id(n)).memory.clone();

    // Claude Code makes the directory before it has anything to save.
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join(".lock"), "").unwrap();
    assert_eq!(memory(1), None);
    for dir in [&shared, &own, &deleted] {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("MEMORY.md"), "x").unwrap();
    }
    for n in 1..=4 {
        assert_eq!(memory(n).as_ref(), Some(&shared), "session {n}");
    }
    assert_eq!(memory(5), Some(own));
    assert_eq!(memory(6), Some(deleted));

    // The user's setting moves it, and the project's comes before that.
    let (users, projects) = (d.0.join("users"), d.0.join("projects"));
    d.write("users/a.md", "x");
    d.write("projects/a.md", "x");
    let setting = |dir: &Path| serde_json::json!({"autoMemoryDirectory": dir}).to_string();
    d.write("config/settings.json", &setting(&users));
    d.write("repo/.claude/settings.local.json", &setting(&projects));
    assert_eq!(memory(2), Some(projects));
    assert_eq!(memory(5), Some(users));
    d.write("config/settings.json", &setting(&d.0.join("nothing-yet")));
    assert_eq!(memory(5), None);
}

#[test]
fn copilot() {
    let d = Dir::new("copilot");
    let id = "fc159ed7-e832-4502-bf8e-5888ae5ebf3a";
    d.write(
        &format!("{id}/workspace.yaml"),
        "id: x\ncwd: /home/u/chat\nname: |-\n  Create a\n  cpcd alias\nsummary: other\ncreated_at: 2026-12-14T02:42:18.114Z\n\
         updated_at: 2099-01-01T00:00:00Z\n",
    );
    d.write("not-a-session/workspace.yaml", "name: x\n");
    d.write("0a5b1b36-9fd2-4413-9e39-d202933093ca/workspace.yaml", "id: x\ncwd: /home/u\n");
    let kept = "0a9a5018-ac67-4b15-bb18-a06e80de3ddf";
    d.write(&format!("{kept}/workspace.yaml"), "cwd: /home/u\n");
    d.write(&format!("{kept}/files/report.md"), "x");
    let unnamed = "0c1d2e3f-0000-4000-8000-000000000001";
    d.write(&format!("{unnamed}/workspace.yaml"), "cwd: /home/u\n");
    d.write(
        &format!("{unnamed}/events.jsonl"),
        "{\"type\":\"session.start\",\"data\":{}}\n{\"type\":\"user.message\",\"data\":{\"content\":\"Deploy to staging\"}}\n",
    );
    d.write("0b73caf8-efc2-4094-94ad-54bf37bb5682.jsonl", "{}");
    let sessions = copilot::scan_in(&d.0);
    // An empty session with no title is left out; one with files stays.
    assert_eq!(sessions.len(), 3, "{sessions:#?}");
    assert_eq!(by_id(&sessions, kept).title, "");
    assert_eq!(by_id(&sessions, unnamed).title, "Deploy to staging");
    let s = by_id(&sessions, id);
    assert_eq!(s.title, "Create a cpcd alias");
    assert_eq!(s.cwd.as_deref(), Some(Path::new("/home/u/chat")));
    assert_eq!(s.updated, ts("2099-01-01T00:00:00Z"));
    assert_eq!(s.files, Some(d.0.join(id).join("files")));
}

#[test]
fn codex() {
    let d = Dir::new("codex");
    let indexed = "01a259bd-5f4e-75b2-b6a1-fb82237f3986";
    let unindexed = "019e1557-431e-79f3-9bb8-3f64fb03a3a2";
    let archived = "01a1b05c-752e-7141-b8b1-39ffa693ca55";
    let rollout = d.write(&format!("sessions/2026/12/09/rollout-2026-12-09T17-38-32-{indexed}.jsonl"), "{}\n");
    d.write(
        &format!("sessions/2026/05/11/rollout-2026-05-11T14-41-40-{unindexed}.jsonl"),
        "{\"type\":\"session_meta\",\"payload\":{\"cwd\":\"/src/h\",\"timestamp\":\"2026-05-11T04:41:40Z\"}}\n\
         {\"type\":\"event_msg\",\"payload\":{\"type\":\"user_message\",\"message\":\"Hello?\"}}\n",
    );
    d.db(
        "state_5.sqlite",
        &format!(
            "create table threads (id text, rollout_path text, created_at integer, updated_at integer, cwd text, \
             title text, archived integer, updated_at_ms integer);
             insert into threads values ('{indexed}', '{}', 1796801912, 1796801950, '/home/u', 'Without tools', 0, null);
             insert into threads values ('{archived}', '/gone', 1, 2, '/x', 'Archived', 1, null);",
            rollout.display()
        ),
    );
    d.write("state_4.sqlite", "");
    d.write("session_index.jsonl", &format!("{{\"id\":\"{indexed}\",\"thread_name\":\"Invent cities\"}}\n"));

    let sessions = codex::scan_in(&d.0, &d.0);
    assert_eq!(sessions.len(), 2, "{sessions:#?}");
    let s = by_id(&sessions, indexed);
    assert_eq!(s.title, "Invent cities");
    assert_eq!(s.cwd.as_deref(), Some(Path::new("/home/u")));
    assert_eq!(s.created, Some(ts("2026-12-09T07:38:32Z")));
    assert_eq!(s.state, d.0.join("sessions/2026/12/09"));
    assert!(s.files.is_none());
    assert_eq!(s.dir(Dest::Files), Some((Dest::Cwd, Path::new("/home/u"))));
    let u = by_id(&sessions, unindexed);
    assert_eq!(u.title, "Hello?");
    assert_eq!(u.cwd.as_deref(), Some(Path::new("/src/h")));

    let memory = || by_id(&codex::scan_in(&d.0, &d.0), indexed).memory.clone();
    assert_eq!(memory(), None);
    d.write("memories_v2/MEMORY.md", "x");
    assert_eq!(memory(), Some(d.0.join("memories_v2")));
    d.write("memories/MEMORY.md", "x");
    assert_eq!(memory(), Some(d.0.join("memories")));
    d.write("config.toml", "[memories]\nversion = \"v2\"\n");
    assert_eq!(memory(), Some(d.0.join("memories_v2")));
}

#[test]
fn opencode() {
    let d = Dir::new("opencode");
    d.db(
        "opencode.db",
        "create table session (id text, parent_id text, directory text, title text, time_created integer, \
         time_updated integer, time_archived integer);
         insert into session values ('ses_a', null, '/src/t', 'Repo overview', 1784518332554, 1784518470720, null);
         insert into session values ('ses_child', 'ses_a', '/src/t', 'Subagent', 1, 2, null);
         insert into session values ('ses_arch', null, '/src/t', 'Archived', 1, 2, 3);
         create table session_v2 (id text, parent_id text, directory text, title text, time_created integer, time_updated integer);
         insert into session_v2 values ('ses_a', null, '/src/t', 'Newer title', 1784518332554, 1784518999999);",
    );
    d.write(
        "storage/session/p1/ses_old.json",
        r#"{"id":"ses_old","directory":"/src/g","title":"Old JSON","time":{"created":1764830347337,"updated":1764830443983}}"#,
    );
    d.write(
        "storage/session/p1/ses_sub.json",
        r#"{"id":"ses_sub","parentID":"ses_old","directory":"/src/g","time":{}}"#,
    );
    let sessions = opencode::scan_in(&d.0);
    assert_eq!(sessions.len(), 2, "{sessions:#?}");
    assert_eq!(by_id(&sessions, "ses_a").title, "Newer title");
    let old = by_id(&sessions, "ses_old");
    assert_eq!(old.cwd.as_deref(), Some(Path::new("/src/g")));
    assert_eq!(old.updated, util::millis(1764830443983).unwrap());
    // OpenCode makes these directories before there is anything in them.
    std::fs::create_dir_all(d.0.join("files/memory/projects")).unwrap();
    assert_eq!(opencode::scan_in(&d.0)[0].memory, None);
    d.write("files/memory/projects/t/notes.md", "x");
    assert_eq!(opencode::scan_in(&d.0)[0].memory, Some(d.0.join("files/memory")));
}

#[test]
fn gemini() {
    let d = Dir::new("gemini");
    let id = "3f2a1b4c-0000-4000-8000-000000000001";
    d.write("tmp/acd/.project_root", "/work/acd\n");
    d.write(
        &format!("tmp/acd/chats/session-2026-12-14T02-00-{}.jsonl", &id[..8]),
        &format!(
            "{{\"sessionId\":\"{id}\",\"projectHash\":\"x\",\"startTime\":\"2026-12-14T02:00:00Z\",\"lastUpdated\":\"2026-12-14T02:01:00Z\"}}\n\
             {{\"id\":\"m1\",\"type\":\"user\",\"content\":[{{\"text\":\"Plan the CLI\"}}]}}\n\
             {{\"$set\":{{\"lastUpdated\":\"2099-01-01T00:00:00Z\"}}}}\n"
        ),
    );
    d.write(&format!("tmp/acd/chats/{id}/sub.jsonl"), "{\"kind\":\"subagent\"}\n");
    let hash = "a".repeat(64);
    d.write(&format!("tmp/{hash}/chats/session-2025-01-01T00-00-legacy01.json"), r#"{"sessionId":"legacy-1","startTime":"2025-01-01T00:00:00Z","lastUpdated":"2025-01-01T00:05:00Z","summary":"Legacy chat","messages":[]}"#);
    d.write("projects.json", r#"{"projects":{"/work/acd":"acd"}}"#);
    d.write("tmp/acd/memory/MEMORY.md", "x");
    d.write(&format!("tmp/{hash}/memory/.extraction-state.json"), "{}");

    let sessions = gemini::scan_in(&d.0);
    assert_eq!(sessions.len(), 2, "{sessions:#?}");
    let s = by_id(&sessions, id);
    assert_eq!(s.title, "Plan the CLI");
    assert_eq!(s.cwd.as_deref(), Some(Path::new("/work/acd")));
    assert_eq!(s.updated, ts("2099-01-01T00:00:00Z"));
    assert_eq!(s.files, Some(d.0.join("tmp/acd").join(id)));
    assert_eq!(s.memory, Some(d.0.join("tmp/acd/memory")));
    let legacy = by_id(&sessions, "legacy-1");
    assert_eq!(legacy.title, "Legacy chat");
    assert!(legacy.cwd.is_none());
    assert!(legacy.memory.is_none());
}

#[test]
fn qwen() {
    let d = Dir::new("qwen");
    let id = "5d2c0000-0000-4000-8000-000000000002";
    let chats = "projects/-work-q/chats";
    d.write(
        &format!("{chats}/{id}.jsonl"),
        "{\"sessionId\":\"x\",\"cwd\":\"/work/q\",\"timestamp\":\"2026-12-14T01:00:00Z\",\"type\":\"user\",\
         \"message\":{\"role\":\"user\",\"parts\":[{\"text\":\"first prompt\"}]}}\n\
         {\"type\":\"system\",\"subtype\":\"custom_title\",\"systemPayload\":{\"customTitle\":\"Named\"}}\n",
    );
    d.write(&format!("{chats}/{id}.title.json"), r#"{"displayName":"Sidecar"}"#);
    let other = "5d2c0000-0000-4000-8000-000000000003";
    d.write(&format!("{chats}/{other}.jsonl"), "{\"cwd\":\"/work/q\",\"type\":\"user\",\"message\":{\"role\":\"user\",\"parts\":[{\"text\":\"just a prompt\"}]}}\n");
    d.write(&format!("{chats}/{other}.ledger.jsonl"), "{\"cwd\":\"/work/q\"}\n");
    let sessions = qwen::scan_in(&d.0);
    assert_eq!(sessions.len(), 2, "{sessions:#?}");
    let s = by_id(&sessions, id);
    assert_eq!(s.title, "Named");
    assert_eq!(s.cwd.as_deref(), Some(Path::new("/work/q")));
    assert_eq!(s.created, Some(ts("2026-12-14T01:00:00Z")));
    assert_eq!(by_id(&sessions, other).title, "just a prompt");

    let tree = "5d2c0000-0000-4000-8000-000000000004";
    d.write(&format!("{chats}/{tree}.jsonl"), "{\"cwd\":\"/work/q/.qwen/worktrees/t\",\"type\":\"user\"}\n");
    let memory = |id: &str| by_id(&qwen::scan_in(&d.0), id).memory.clone();
    assert_eq!(memory(id), None);
    d.write("memories/user.md", "x");
    assert_eq!(memory(id), Some(d.0.join("memories")));
    // Named with the start of the SHA-256 of "/work/q".
    d.write("projects/-work-q-63db4a1ac5d0d87a/memory/MEMORY.md", "x");
    assert_eq!(memory(id), Some(d.0.join("projects/-work-q-63db4a1ac5d0d87a/memory")));
    assert_eq!(memory(tree), memory(id));
}

#[test]
fn goose() {
    let d = Dir::new("goose");
    d.db(
        "db/sessions.db",
        "create table sessions (id text, name text, description text, working_dir text, created_at text, \
         updated_at text, session_type text, archived_at text);
         insert into sessions values ('20261214_1', 'Fix tests', '', '/src/g', '2026-12-14 01:00:00', '2026-12-14 02:00:00', 'user', null);
         insert into sessions values ('20250708_130943', '', 'Imported', '/home/u', '2025-07-08T03:09:43Z', '2025-07-08T03:10:00Z', 'user', null);
         insert into sessions values ('20261214_2', 'Sub', '', '/src/g', '2026-12-14 01:00:00', '2026-12-14 02:00:00', 'sub_agent', null);",
    );
    let project = d.write("proj/.goose/memory/style.txt", "x");
    let global = d.write("config/memory/me.txt", "x");
    let (project, global) = (project.parent().unwrap(), global.parent().unwrap());
    d.db(
        "db/sessions.db",
        &format!(
            "insert into sessions values ('20261214_3', 'Here', '', '{}', '2026-12-14 01:00:00', '2026-12-14 02:00:00', 'user', null);",
            d.0.join("proj").display()
        ),
    );
    let sessions = goose::scan_in(&d.0.join("db"), global);
    assert_eq!(sessions.len(), 3, "{sessions:#?}");
    assert_eq!(by_id(&sessions, "20261214_3").memory.as_deref(), Some(project));
    let s = by_id(&sessions, "20261214_1");
    assert_eq!(s.memory.as_deref(), Some(global));
    assert_eq!(s.title, "Fix tests");
    assert_eq!(s.updated, ts("2026-12-14T02:00:00Z"));
    assert_eq!(by_id(&sessions, "20250708_130943").title, "Imported");

    d.write(
        "legacy/20250708_130706.jsonl",
        "{\"working_dir\":\"/home/u\",\"description\":\"Basic greeting\"}\n{\"role\":\"user\"}\n",
    );
    let legacy = goose::scan_in(&d.0.join("legacy"), &d.0.join("none"));
    assert_eq!(legacy.len(), 1);
    assert_eq!(legacy[0].title, "Basic greeting");
    assert_eq!(legacy[0].cwd.as_deref(), Some(Path::new("/home/u")));
    assert!(legacy[0].created.is_some());
    assert!(legacy[0].memory.is_none());
}

#[test]
fn cursor() {
    let d = Dir::new("cursor");
    d.write(
        "chats/abc/chat-1/meta.json",
        r#"{"schemaVersion":1,"createdAtMs":1796000000000,"updatedAtMs":1796000100000,"hasConversation":true,"title":"Refactor","cwd":"/src/c"}"#,
    );
    d.write("chats/abc/chat-2/meta.json", r#"{"hasConversation":false,"updatedAtMs":1}"#);
    d.write("chats/abc/chat-3/meta.json", r#"{"isSubagent":true,"updatedAtMs":1}"#);
    d.write("chats/abc/chat-5/meta.json", r#"{"updatedAtMs":1,"title":"Never used"}"#);
    let hexed = |json: &str| json.bytes().map(|b| format!("{b:02x}")).collect::<String>();
    let meta = hexed(r#"{"agentId":"chat-4","name":"From store","createdAt":1796000000000,"latestRootBlobId":"b1"}"#);
    d.db(
        "chats/def/chat-4/store.db",
        &format!("create table meta (key text, value text); insert into meta values ('0', '{meta}');"),
    );
    let empty = hexed(r#"{"agentId":"chat-6","name":"Empty","latestRootBlobId":""}"#);
    d.db(
        "chats/def/chat-6/store.db",
        &format!("create table meta (key text, value text); insert into meta values ('0', '{empty}');"),
    );
    d.write("data/projects/src-c/agent-transcripts/chat-1/chat-1.jsonl", "{}\n");
    let stores = d.0.join("stores");
    d.write("stores/chat-1/files/memory/MEMORY.md", "x");
    d.write("stores/t3-u12/files/memory/MEMORY.md", "x");
    d.write("stores/t3/files/memory/MEMORY.md", "x");
    let sessions = cursor::scan_in(&d.0, &d.0.join("data"), &stores);
    assert_eq!(sessions.len(), 2, "{sessions:#?}");
    let s = by_id(&sessions, "chat-1");
    assert_eq!(s.title, "Refactor");
    assert!(s.transcript.is_some());
    assert_eq!(s.cwd.as_deref(), Some(Path::new("/src/c")));
    assert_eq!(s.updated, util::millis(1796000100000).unwrap());
    assert_eq!(s.memory, Some(stores.join("chat-1/files/memory")));
    assert_eq!(by_id(&sessions, "chat-4").title, "From store");
    assert_eq!(by_id(&sessions, "chat-4").memory, Some(stores.join("t3-u12/files/memory")));
}

#[test]
fn crush() {
    let d = Dir::new("crush");
    let project = d.0.join("proj");
    d.db(
        "proj/.crush/crush.db",
        "create table sessions (id text, parent_session_id text, title text, created_at integer, updated_at integer);
         insert into sessions values ('s1', null, 'Add tests', 1796000000, 1796000500);
         insert into sessions values ('s2', 's1', 'Child', 1796000000, 1796000500);",
    );
    d.write(
        "global/projects.json",
        &serde_json::json!({"projects": [
            {"path": project, "data_dir": ".crush", "last_accessed": "2026-12-14T00:00:00Z"},
            {"path": "/missing"},
        ]})
        .to_string(),
    );
    let sessions = crush::scan_in(&d.0.join("global"));
    assert_eq!(sessions.len(), 1, "{sessions:#?}");
    assert_eq!(sessions[0].title, "Add tests");
    assert_eq!(sessions[0].cwd.as_deref(), Some(project.as_path()));
    assert_eq!(sessions[0].state, project.join(".crush"));
}

#[test]
fn droid() {
    let d = Dir::new("droid");
    let id = "6e1f0000-0000-4000-8000-000000000004";
    d.write(
        &format!("-src-d/{id}.jsonl"),
        &format!(
            "{{\"type\":\"session_start\",\"id\":\"{id}\",\"title\":\"Ship it\",\"cwd\":\"/src/d\"}}\n\
             {{\"type\":\"message\",\"timestamp\":\"2026-12-14T03:00:00Z\",\"message\":{{\"role\":\"user\",\"content\":\"go\"}}}}\n"
        ),
    );
    // A subagent a session called is left out; a fork of a session is listed.
    let child = "6e1f0000-0000-4000-8000-000000000005";
    d.write(
        &format!("-src-d/{child}.jsonl"),
        &format!("{{\"type\":\"session_start\",\"id\":\"{child}\",\"callingSessionId\":\"{id}\"}}\n"),
    );
    let fork = "6e1f0000-0000-4000-8000-000000000007";
    d.write(
        &format!("-src-d/{fork}.jsonl"),
        &format!("{{\"type\":\"session_start\",\"id\":\"{fork}\",\"parent\":\"{id}\",\"sessionTitle\":\"Forked\"}}\n"),
    );
    let archived = "6e1f0000-0000-4000-8000-000000000006";
    d.write(&format!("{archived}.jsonl"), &format!("{{\"type\":\"session_start\",\"id\":\"{archived}\"}}\n"));
    d.write(&format!("{archived}.settings.json"), r#"{"archivedAt":"2026-12-14T00:00:00Z"}"#);
    let btw = "6e1f0000-0000-4000-8000-000000000008";
    d.write(&format!("btw/{btw}.jsonl"), &format!("{{\"type\":\"session_start\",\"id\":\"{btw}\"}}\n"));
    let sessions = droid::scan_in(&d.0);
    assert_eq!(sessions.len(), 2, "{sessions:#?}");
    let s = by_id(&sessions, id);
    assert_eq!(s.title, "Ship it");
    assert_eq!(s.cwd.as_deref(), Some(Path::new("/src/d")));
    assert_eq!(s.created, Some(ts("2026-12-14T03:00:00Z")));
    assert_eq!(by_id(&sessions, fork).title, "Forked");
}

#[test]
fn pi() {
    let d = Dir::new("pi");
    d.write(
        "--src-p--/2026-12-14T03-00-00-000Z_0193a.jsonl",
        "{\"type\":\"session\",\"version\":3,\"id\":\"0193a\",\"timestamp\":\"2026-12-14T03:00:00Z\",\"cwd\":\"/src/p\"}\n\
         {\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"hello pi\"}],\"timestamp\":1796000000000}}\n",
    );
    d.write(
        "--src-p--/2026-12-14T04-00-00-000Z_0193b.jsonl",
        "{\"type\":\"session\",\"id\":\"0193b\",\"cwd\":\"/src/p\"}\n{\"type\":\"session_info\",\"name\":\"Named session\"}\n",
    );
    let sessions = pi::scan_in(&d.0);
    assert_eq!(sessions.len(), 2, "{sessions:#?}");
    assert_eq!(by_id(&sessions, "0193a").title, "hello pi");
    assert_eq!(by_id(&sessions, "0193a").created, Some(ts("2026-12-14T03:00:00Z")));
    assert_eq!(by_id(&sessions, "0193b").title, "Named session");
}

#[test]
fn kiro() {
    let d = Dir::new("kiro");
    d.write(
        "sessions/0123456789abcdef/sess-1/session.json",
        r#"{"id":"sess-1","title":"Kiro work","workspacePaths":["/src/k"],"createdAt":"2026-12-14T00:00:00Z","lastModifiedAt":"2026-12-14T01:00:00Z"}"#,
    );
    d.write("sessions/0123456789abcdef/sess-2/session.json", r#"{"id":"sess-2","parentSessionId":"sess-1"}"#);
    d.write(
        "sessions/cli/7c0e0000-0000-4000-8000-000000000007.json",
        r#"{"title":"Old Kiro","cwd":"/src/o","created_at":1796000000,"updated_at":1796000100}"#,
    );
    let sessions = kiro::scan_in(&d.0);
    assert_eq!(sessions.len(), 2, "{sessions:#?}");
    let s = by_id(&sessions, "sess-1");
    assert_eq!(s.cwd.as_deref(), Some(Path::new("/src/k")));
    assert_eq!(s.updated, ts("2026-12-14T01:00:00Z"));
    assert_eq!(s.state, d.0.join("sessions/0123456789abcdef/sess-1"));
    let old = by_id(&sessions, "7c0e0000-0000-4000-8000-000000000007");
    assert_eq!(old.title, "Old Kiro");
    assert_eq!(old.updated, util::seconds(1796000100).unwrap());

    let memory = || kiro::scan_in(&d.0)[0].memory.clone();
    assert_eq!(memory(), None);
    std::fs::create_dir_all(d.0.join("memories")).unwrap();
    d.write("identities/me/memories/a.md", "x");
    assert_eq!(memory(), Some(d.0.join("identities/me/memories")));
}
