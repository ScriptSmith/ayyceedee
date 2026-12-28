use std::path::{Path, PathBuf};

use clap::ValueEnum;
use jiff::Timestamp;
use serde::Serialize;

use crate::util;

/// The coding agents whose sessions acd knows how to find.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Agent {
    #[value(alias = "claude-code", alias = "cc")]
    Claude,
    Codex,
    #[value(alias = "github-copilot", alias = "gh")]
    Copilot,
    #[value(alias = "oc")]
    Opencode,
    Gemini,
    Qwen,
    Goose,
    #[value(alias = "cursor-agent")]
    Cursor,
    Crush,
    #[value(alias = "factory")]
    Droid,
    Pi,
    Kiro,
}

impl Agent {
    pub const ALL: &[Agent] = &[
        Agent::Claude,
        Agent::Codex,
        Agent::Copilot,
        Agent::Opencode,
        Agent::Gemini,
        Agent::Qwen,
        Agent::Goose,
        Agent::Cursor,
        Agent::Crush,
        Agent::Droid,
        Agent::Pi,
        Agent::Kiro,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
            Agent::Copilot => "copilot",
            Agent::Opencode => "opencode",
            Agent::Gemini => "gemini",
            Agent::Qwen => "qwen",
            Agent::Goose => "goose",
            Agent::Cursor => "cursor",
            Agent::Crush => "crush",
            Agent::Droid => "droid",
            Agent::Pi => "pi",
            Agent::Kiro => "kiro",
        }
    }

    pub fn product(self) -> &'static str {
        match self {
            Agent::Claude => "Claude Code",
            Agent::Codex => "Codex CLI",
            Agent::Copilot => "GitHub Copilot CLI",
            Agent::Opencode => "OpenCode",
            Agent::Gemini => "Gemini CLI",
            Agent::Qwen => "Qwen Code",
            Agent::Goose => "Goose",
            Agent::Cursor => "Cursor CLI",
            Agent::Crush => "Crush",
            Agent::Droid => "Factory Droid",
            Agent::Pi => "Pi",
            Agent::Kiro => "Kiro CLI",
        }
    }

    /// Whether the agent keeps what it remembers between sessions in a directory. Copilot's
    /// memories are in the user's GitHub account, and Crush's in its sessions' database.
    pub fn keeps_memory(self) -> bool {
        !matches!(self, Agent::Copilot | Agent::Crush | Agent::Droid | Agent::Pi)
    }

    /// Whether the agent leaves word of which of its sessions are open.
    pub fn tells_running(self) -> bool {
        matches!(self, Agent::Claude | Agent::Copilot)
    }

    /// The agent's program.
    pub fn command(self) -> &'static str {
        match self {
            Agent::Cursor => "cursor-agent",
            Agent::Kiro => "kiro-cli",
            _ => self.name(),
        }
    }
}

/// Which of a session's directories to go to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Dest {
    /// The session's scratch or artifact directory, made if it is missing. For agents that
    /// keep none, the directory the session ran in
    #[default]
    Files,
    /// Where the agent keeps the session's transcript and other records
    State,
    /// The directory the session ran in
    Cwd,
    /// Where the agent keeps what it remembers between sessions: for the session's project, or
    /// for all of them
    Memory,
}

impl Dest {
    pub fn name(self) -> &'static str {
        match self {
            Dest::Files => "files",
            Dest::State => "state",
            Dest::Cwd => "cwd",
            Dest::Memory => "memory",
        }
    }
}

/// What to do with the chosen session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Go(Dest),
    /// Resume it in its agent, in the directory it ran in.
    Resume,
    /// Show its conversation in the pager.
    Read,
    /// Print its ID.
    Id,
}

impl Action {
    pub const ALL: [Action; 7] = [
        Action::Go(Dest::Files),
        Action::Go(Dest::State),
        Action::Go(Dest::Cwd),
        Action::Go(Dest::Memory),
        Action::Resume,
        Action::Read,
        Action::Id,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Action::Go(d) => d.name(),
            Action::Resume => "resume",
            Action::Read => "read",
            Action::Id => "id",
        }
    }

    pub fn next(self) -> Action {
        let i = Action::ALL.iter().position(|&a| a == self).unwrap_or(0);
        Action::ALL[(i + 1) % Action::ALL.len()]
    }

    pub fn previous(self) -> Action {
        let i = Action::ALL.iter().position(|&a| a == self).unwrap_or(0);
        Action::ALL[(i + Action::ALL.len() - 1) % Action::ALL.len()]
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Session {
    pub agent: Agent,
    pub id: String,
    /// On one line; empty when the agent gave the session no title.
    pub title: String,
    pub cwd: Option<PathBuf>,
    #[serde(serialize_with = "millis_opt")]
    pub created: Option<Timestamp>,
    #[serde(serialize_with = "millis")]
    pub updated: Timestamp,
    /// The scratch or artifact directory, which may not exist yet.
    pub files: Option<PathBuf>,
    pub state: PathBuf,
    /// The agent's memory directory, if it has saved anything there.
    pub memory: Option<PathBuf>,
    /// Where the session's messages are.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcript: Option<Transcript>,
    /// Whether its agent has it open now, for agents that say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub running: Option<Running>,
}

/// What a session that is open in its agent is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Running {
    /// The agent is at work on it.
    Working,
    /// The agent is waiting for you.
    Waiting,
    /// Open, doing whatever it is doing.
    Open,
}

/// Times in JSON, all to the millisecond.
fn millis<S: serde::Serializer>(t: &Timestamp, s: S) -> Result<S::Ok, S::Error> {
    s.collect_str(&format_args!("{t:.3}"))
}

fn millis_opt<S: serde::Serializer>(t: &Option<Timestamp>, s: S) -> Result<S::Ok, S::Error> {
    match t {
        Some(t) => millis(t, s),
        None => s.serialize_none(),
    }
}

/// Where a session's messages are kept.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Transcript {
    /// A JSON Lines file, or a JSON file with a list of messages.
    File(PathBuf),
    /// OpenCode's database, holding the session's message parts.
    Opencode(PathBuf),
    /// Goose's database.
    Goose(PathBuf),
    /// A Crush project's database.
    Crush(PathBuf),
}

impl Session {
    pub fn new(agent: Agent, id: impl Into<String>, updated: Timestamp, state: PathBuf) -> Session {
        Session {
            agent,
            id: id.into(),
            title: String::new(),
            cwd: None,
            created: None,
            updated,
            files: None,
            state,
            memory: None,
            transcript: None,
            running: None,
        }
    }

    pub fn title(mut self, title: &str) -> Session {
        self.title = util::one_line(title);
        self
    }

    /// The command that resumes this session in its agent, to run in its working directory,
    /// which some agents need: the config file's, or the agent's own.
    pub fn resume_command(&self) -> Option<Vec<String>> {
        let usual = self.usual_resume_command()?;
        let Some(words) = crate::config::get().resume.get(&self.agent) else { return Some(usual) };
        let file = match &self.transcript {
            Some(Transcript::File(path)) => Some(path.display().to_string()),
            _ => None,
        };
        let cwd = self.cwd.as_ref().map(|c| c.display().to_string());
        words
            .iter()
            .map(|w| {
                let mut w = w.replace("{id}", &self.id);
                for (name, value) in [("{file}", &file), ("{cwd}", &cwd)] {
                    if w.contains(name) {
                        w = w.replace(name, value.as_deref()?);
                    }
                }
                Some(w)
            })
            .collect()
    }

    /// docs/sources.md cites each agent's documentation or code for these.
    fn usual_resume_command(&self) -> Option<Vec<String>> {
        let options: &[&str] = match self.agent {
            // A scratchpad left without its transcript has nothing to resume.
            Agent::Claude if self.transcript.is_none() => return None,
            Agent::Claude => &["--resume"],
            Agent::Codex => &["resume"],
            Agent::Copilot => return Some(vec!["copilot".into(), format!("--resume={}", self.id)]),
            Agent::Opencode => &["--session"],
            Agent::Gemini | Agent::Qwen | Agent::Cursor | Agent::Droid => &["--resume"],
            Agent::Goose => &["session", "--resume", "--session-id"],
            Agent::Crush => &["--session"],
            // Pi takes the session's file, and then runs in the directory it records.
            Agent::Pi => match &self.transcript {
                Some(Transcript::File(path)) => {
                    return Some(vec!["pi".into(), "--session".into(), path.display().to_string()]);
                }
                _ => return None,
            },
            Agent::Kiro => &["chat", "--resume-id"],
        };
        let mut cmd = vec![self.agent.command().to_string()];
        cmd.extend(options.iter().map(|o| o.to_string()));
        cmd.push(self.id.clone());
        Some(cmd)
    }

    /// The directory for `dest`, and the kind it turned out to be: files falls back to the
    /// session's working directory, and that to its state directory. None only for memory.
    pub fn dir(&self, dest: Dest) -> Option<(Dest, &Path)> {
        Some(match (dest, &self.files, &self.cwd) {
            (Dest::Memory, ..) => (Dest::Memory, self.memory.as_deref()?),
            (Dest::Files, Some(files), _) => (Dest::Files, files),
            (Dest::Files | Dest::Cwd, _, Some(cwd)) => (Dest::Cwd, cwd),
            _ => (Dest::State, &self.state),
        })
    }

    /// Why there is no memory directory to go to.
    pub fn no_memory(&self) -> String {
        let product = self.agent.product();
        match &self.cwd {
            _ if !self.agent.keeps_memory() => format!("{product} keeps no memory directory"),
            Some(cwd) => format!("{product} has saved no memory for {}", util::tilde(cwd)),
            None => format!("{product} has saved no memory for this session"),
        }
    }

    /// The directory for `dest`, made first if it is the files directory.
    pub fn open(&self, dest: Dest) -> Result<PathBuf, String> {
        let (kind, dir) = self.dir(dest).ok_or_else(|| self.no_memory())?;
        if kind == Dest::Files && !dir.is_dir() {
            util::create_dir_private(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
        }
        if !dir.is_dir() {
            let what = match kind {
                Dest::Cwd => "working",
                Dest::Memory => "memory",
                Dest::Files | Dest::State => "state",
            };
            return Err(format!(
                "{} no longer exists; it was the {what} directory of {} session {}",
                dir.display(),
                self.agent.name(),
                self.id
            ));
        }
        Ok(dir.to_path_buf())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_cycle() {
        let mut a = Action::Go(Dest::Files);
        let seen: Vec<&str> = (0..7)
            .map(|_| {
                a = a.next();
                a.name()
            })
            .collect();
        assert_eq!(seen, ["state", "cwd", "memory", "resume", "read", "id", "files"]);
        assert_eq!(Action::Go(Dest::Files).previous(), Action::Id);
        assert_eq!(Action::Resume.previous().next(), Action::Resume);
    }

    #[test]
    fn falls_back() {
        let t = Timestamp::UNIX_EPOCH;
        let mut s = Session::new(Agent::Codex, "x", t, "/state".into());
        assert_eq!(s.dir(Dest::Files), Some((Dest::State, Path::new("/state"))));
        assert_eq!(s.dir(Dest::Cwd), Some((Dest::State, Path::new("/state"))));
        s.cwd = Some("/work".into());
        assert_eq!(s.dir(Dest::Files), Some((Dest::Cwd, Path::new("/work"))));
        assert_eq!(s.dir(Dest::State), Some((Dest::State, Path::new("/state"))));
        s.files = Some("/files".into());
        assert_eq!(s.dir(Dest::Files), Some((Dest::Files, Path::new("/files"))));
        assert_eq!(s.dir(Dest::Cwd), Some((Dest::Cwd, Path::new("/work"))));
        // Memory has no other directory to fall back to.
        assert_eq!(s.dir(Dest::Memory), None);
        assert_eq!(s.open(Dest::Memory), Err("Codex CLI has saved no memory for /work".into()));
        s.memory = Some("/memory".into());
        assert_eq!(s.dir(Dest::Memory), Some((Dest::Memory, Path::new("/memory"))));
        s.agent = Agent::Crush;
        s.memory = None;
        assert_eq!(s.open(Dest::Memory), Err("Crush keeps no memory directory".into()));
    }
}
