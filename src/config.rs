//! Settings from acd's config file. Options on the command line and ACD_* variables come
//! before them.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::OnceLock;

use clap::ValueEnum;
use serde::Deserialize;

use crate::picker::Height;
use crate::session::{Action, Agent};
use crate::util::{self, env_dir};

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    action: Option<String>,
    agents: Option<Vec<String>>,
    height: Option<HeightValue>,
    messages: Option<bool>,
    icons: Option<String>,
    status: Option<bool>,
    preview: Option<bool>,
    mouse: Option<bool>,
    cache: Option<bool>,
    #[serde(default)]
    resume: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum HeightValue {
    Sessions(u16),
    Text(String),
}

/// The settings, as the file gives them.
#[derive(Debug, Default, PartialEq)]
pub struct Config {
    pub action: Option<Action>,
    pub agents: Option<Vec<Agent>>,
    pub height: Option<Height>,
    pub messages: Option<bool>,
    pub icons: Option<Icons>,
    /// Whether to mark sessions that are open in their agents.
    pub status: Option<bool>,
    pub preview: Option<bool>,
    /// Whether the picker takes clicks and the wheel from the mouse.
    pub mouse: Option<bool>,
    pub cache: Option<bool>,
    /// Commands to resume sessions with, as words, by agent.
    pub resume: HashMap<Agent, Vec<String>>,
}

/// How the picker shows agents.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Icons {
    /// With Nerd Font icons if the terminal seems to have them, else by name.
    #[default]
    Auto,
    /// By name.
    None,
    /// With icons from a Nerd Font.
    Nerd,
    /// With symbols most fonts have.
    Unicode,
}

impl Icons {
    /// Auto as Nerd or None, from what can be told of the terminal.
    pub fn resolve(self) -> Icons {
        match self {
            Icons::Auto if nerd_font() => Icons::Nerd,
            Icons::Auto => Icons::None,
            other => other,
        }
    }
}

/// Whether the terminal seems to have a Nerd Font, as has-nerd-font tells from the environment
/// and the terminal's settings, or in a VTE terminal, from the fonts installed. In tmux, from
/// the terminal its client runs in.
fn nerd_font() -> bool {
    let mut vars: Vec<(String, String)> = std::env::vars().collect();
    if std::env::var_os("TMUX").is_some()
        && let Some(outer) = tmux_answer().as_deref().and_then(outer_terminal)
    {
        vars.retain(|(k, _)| k != "TERM" && k != "TERM_PROGRAM");
        vars.extend(outer);
    }
    match has_nerd_font::detect(&vars).detected {
        Some(found) => found,
        None => vte(&vars) && fonts_have_icons(),
    }
}

/// Whether the terminal is built on VTE, as GNOME Terminal, Ptyxis and Tilix are, and on this
/// machine rather than at the other end of SSH. VTE sets VTE_VERSION for the programs it starts.
fn vte(vars: &[(String, String)]) -> bool {
    let var = |key: &str| vars.iter().rev().find(|(k, _)| k == key).is_some_and(|(_, v)| !v.is_empty());
    var("VTE_VERSION") && !var("SSH_TTY") && !var("SSH_CONNECTION")
}

/// Whether an installed font has every agent's Nerd Font icon, as fontconfig's fc-list says.
/// VTE draws a character its font lacks in another font that has it, so any font will do.
fn fonts_have_icons() -> bool {
    let chars: Vec<String> = Agent::ALL
        .iter()
        .filter_map(|&agent| crate::picker::icon(Icons::Nerd, agent))
        .map(|c| format!("{:x}", u32::from(c)))
        .collect();
    std::process::Command::new("fc-list")
        .args([format!(":charset={}", chars.join(" ")), "family".into()])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .is_ok_and(|out| out.status.success() && !out.stdout.is_empty())
}

/// What tmux says of the terminal its client runs in: its TERM, a tab, and what the terminal
/// calls itself, if it answered.
fn tmux_answer() -> Option<String> {
    let out = std::process::Command::new("tmux")
        .args(["display-message", "-p", "#{client_termname}\t#{client_termtype}"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    String::from_utf8(out.stdout).ok()
}

/// TERM, TERM_PROGRAM and VTE_VERSION as the terminal tmux runs in would set them, from
/// tmux's answer, with an empty value for one it would leave unset. VTE calls itself VTE(7802).
fn outer_terminal(answer: &str) -> Option<Vec<(String, String)>> {
    let (name, kind) = answer.trim_end_matches(['\r', '\n']).split_once('\t')?;
    if name.is_empty() {
        return None;
    }
    let (program, version) = kind.split_at(kind.find([' ', '(']).unwrap_or(kind.len()));
    let mut vars = vec![("TERM".to_string(), name.to_string())];
    match program.to_ascii_lowercase().as_str() {
        "vte" => {
            vars.push(("TERM_PROGRAM".into(), String::new()));
            vars.push(("VTE_VERSION".into(), version.trim_matches(['(', ')']).to_string()));
        }
        // A terminal that didn't say what it is, so VTE_VERSION may still be right.
        "" => vars.push(("TERM_PROGRAM".into(), String::new())),
        other => {
            let program = if other == "iterm2" { "iTerm.app" } else { other };
            vars.push(("TERM_PROGRAM".into(), program.to_string()));
            // tmux's VTE_VERSION is from the terminal it started in, not this one.
            vars.push(("VTE_VERSION".into(), String::new()));
        }
    }
    Some(vars)
}

static CONFIG: OnceLock<Config> = OnceLock::new();

/// The settings in use, set once at the start.
pub fn get() -> &'static Config {
    CONFIG.get_or_init(Config::default)
}

pub fn set(config: Config) {
    let _ = CONFIG.set(config);
}

/// $ACD_CONFIG, or config.toml in the ayyceedee directory in the user's config directory.
pub fn path() -> Option<PathBuf> {
    if let Some(path) = env_dir("ACD_CONFIG") {
        return Some(path);
    }
    let base = if cfg!(windows) {
        env_dir("APPDATA")?
    } else {
        env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| util::home().join(".config"))
    };
    Some(base.join("ayyceedee").join("config.toml"))
}

pub fn load() -> Result<Config, String> {
    let Some(path) = path() else { return Ok(Config::default()) };
    match std::fs::read_to_string(&path) {
        Ok(text) => parse(&text).map_err(|e| format!("{}: {e}", util::tilde(&path))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(format!("{}: {e}", util::tilde(&path))),
    }
}

pub fn parse(text: &str) -> Result<Config, String> {
    let file: File = toml::from_str(text).map_err(|e| e.message().to_string())?;
    let agent = |name: &str| {
        Agent::from_str(name, true)
            .map_err(|_| format!("{name:?} is not an agent ayyceedee knows; acd agents lists them"))
    };
    let action = match file.action.as_deref() {
        None => None,
        Some(name) => Some(
            Action::ALL
                .into_iter()
                .find(|a| a.name() == name)
                .ok_or_else(|| format!("action {name:?}: use files, state, cwd, memory, resume, read or id"))?,
        ),
    };
    let height = match file.height {
        None => None,
        Some(HeightValue::Sessions(n)) => Some(n.to_string().parse::<Height>()?),
        Some(HeightValue::Text(t)) => Some(t.parse::<Height>()?),
    };
    let icons = match file.icons.as_deref() {
        None => None,
        Some("auto") => Some(Icons::Auto),
        Some("nerd") => Some(Icons::Nerd),
        Some("unicode") => Some(Icons::Unicode),
        Some("none") => Some(Icons::None),
        Some(other) => return Err(format!("icons {other:?}: use \"auto\", \"nerd\", \"unicode\" or \"none\"")),
    };
    let mut resume = HashMap::new();
    for (name, command) in &file.resume {
        let words = words(command).ok_or_else(|| format!("resume.{name}: unmatched quote in {command:?}"))?;
        if words.is_empty() {
            return Err(format!("resume.{name} is empty"));
        }
        resume.insert(agent(name)?, words);
    }
    Ok(Config {
        action,
        agents: file.agents.map(|names| names.iter().map(|n| agent(n)).collect()).transpose()?,
        height,
        messages: file.messages,
        icons,
        status: file.status,
        preview: file.preview,
        mouse: file.mouse,
        cache: file.cache,
        resume,
    })
}

/// A command split into words as a shell would, with quotes but no expansions.
fn words(command: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => out.extend(word.take()),
            '\'' => {
                let w = word.get_or_insert_with(String::new);
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => w.push(c),
                    }
                }
            }
            '"' => {
                let w = word.get_or_insert_with(String::new);
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => w.push(chars.next()?),
                        c => w.push(c),
                    }
                }
            }
            '\\' => word.get_or_insert_with(String::new).push(chars.next()?),
            c => word.get_or_insert_with(String::new).push(c),
        }
    }
    out.extend(word);
    Some(out)
}

/// A file with every setting, commented out, for `acd config`.
pub fn template() -> String {
    let path = path().map(|p| util::tilde(&p)).unwrap_or_else(|| "config.toml".into());
    format!(
        r#"# ayyceedee's settings. Save this as {path}
# and uncomment what you want to change.
# Options on the command line and ACD_* variables come before these.

# What enter does in the picker at first, and what --latest does: files, state, cwd,
# memory, resume, read or id.
# action = "files"

# Which agents' sessions to list, all of them if not set.
# agents = ["claude", "codex", "copilot"]

# How many sessions the picker shows, or how much of the terminal it takes, as in "50%".
# height = 20

# Whether the picker starts out searching what was said in sessions too.
# messages = false

# Whether the picker starts with the preview of the conversation shown.
# preview = false

# Whether the picker takes the mouse: the wheel moves through the list or scrolls the
# preview, a click selects a session and a double click does what enter does. Most
# terminals still select text with Shift held; false leaves the mouse to the terminal.
# mouse = true

# How the picker shows agents: with icons from a Nerd Font when the terminal seems to have
# one, and by name otherwise ("auto"); always with Nerd Font icons ("nerd"); with symbols
# that most fonts have ("unicode"); or by name ("none").
# icons = "auto"

# Whether to mark sessions that are open in their agents now: ● working, ○ waiting for you,
# ◎ open. Claude Code and Copilot say which of their sessions are open.
# status = true

# Whether to keep the text of messages, so that searching them again is quick.
# cache = true

# Commands to resume sessions with, for agents you run with options of your own. {{id}} is
# the session's ID, {{file}} its transcript and {{cwd}} the directory it ran in.
# [resume]
# claude = "claude --resume {{id}} --permission-mode plan"
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() {
        let c = parse(
            "action = \"resume\"\nagents = [\"claude\", \"gh\"]\nheight = \"50%\"\nicons = \"nerd\"\n\
             [resume]\nclaude = \"claude --resume {id} --model 'opus 5'\"\n",
        )
        .unwrap();
        assert_eq!(c.action, Some(Action::Resume));
        assert_eq!(c.agents, Some(vec![Agent::Claude, Agent::Copilot]));
        assert_eq!(c.height, Some(Height::Percent(50)));
        assert_eq!(c.icons, Some(Icons::Nerd));
        assert_eq!(c.resume[&Agent::Claude], ["claude", "--resume", "{id}", "--model", "opus 5"]);
        assert_eq!(parse("height = 12").unwrap().height, Some(Height::Sessions(12)));
        assert_eq!(parse("mouse = false").unwrap().mouse, Some(false));
        assert_eq!(parse("").unwrap(), Config::default());
        assert!(parse("colour = true").is_err());
        assert!(parse("action = \"go\"").is_err());
        assert!(parse("agents = [\"nope\"]").is_err());
        assert!(parse("[resume]\nclaude = \"claude 'x\"").is_err());
    }

    fn vars(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn reads_tmux() {
        let named =
            |term: &str, program: &str| Some(vars(&[("TERM", term), ("TERM_PROGRAM", program), ("VTE_VERSION", "")]));
        assert_eq!(outer_terminal("xterm-ghostty\t\n"), Some(vars(&[("TERM", "xterm-ghostty"), ("TERM_PROGRAM", "")])));
        assert_eq!(outer_terminal("xterm-kitty\tkitty(0.51.1)\n"), named("xterm-kitty", "kitty"));
        assert_eq!(outer_terminal("xterm-256color\tWezTerm 20240203-110809\n"), named("xterm-256color", "wezterm"));
        assert_eq!(outer_terminal("xterm-256color\tiTerm2 3.5.0\n"), named("xterm-256color", "iTerm.app"));
        assert_eq!(
            outer_terminal("xterm-256color\tVTE(8201)\n"),
            Some(vars(&[("TERM", "xterm-256color"), ("TERM_PROGRAM", ""), ("VTE_VERSION", "8201")]))
        );
        assert_eq!(outer_terminal("\t\n"), None);
        assert_eq!(outer_terminal(""), None);
    }

    #[test]
    fn knows_vte() {
        assert!(vte(&vars(&[("TERM", "xterm-256color"), ("VTE_VERSION", "8201")])));
        assert!(!vte(&vars(&[("TERM", "xterm-256color")])));
        assert!(!vte(&vars(&[("VTE_VERSION", "8201"), ("SSH_CONNECTION", "10.0.0.2 51234 10.0.0.1 22")])));
        // In tmux, from a client in a terminal that isn't VTE.
        assert!(!vte(&vars(&[("VTE_VERSION", "8201"), ("TERM_PROGRAM", "kitty"), ("VTE_VERSION", "")])));
    }

    #[test]
    fn template_parses() {
        let uncommented: String = template()
            .lines()
            .filter_map(|l| l.strip_prefix("# "))
            .filter(|l| l.contains(" = ") || l.starts_with('['))
            .map(|l| format!("{l}\n"))
            .collect();
        parse(&uncommented).unwrap();
    }
}
