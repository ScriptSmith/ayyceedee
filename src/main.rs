mod actions;
mod agents;
mod cli;
mod config;
mod filter;
mod messages;
mod picker;
mod session;
mod shell;
mod util;
mod when;

use std::io::{self, IsTerminal, Write};
use std::path::Path;

use clap::{CommandFactory, Parser, ValueEnum};
use jiff::Timestamp;
use jiff::tz::TimeZone;

use crate::cli::{Cli, Command, Pick};
use crate::filter::{Filter, Haystack, Query};
use crate::messages::Hit;
use crate::picker::Outcome;
use crate::session::{Action, Agent, Dest, Session};
use crate::shell::Shell;

/// The exit status when the picker is cancelled, as for fzf.
const CANCELLED: i32 = 130;

/// The exit status for errors, as for grep: 1 means nothing matched.
const FAILED: i32 = 2;

/// The variables that stand in for options.
const ENV_OPTIONS: [(&str, &str, &str); 3] =
    [("ACD_AGENTS", "--agent", "-a"), ("ACD_TO", "--to", "-t"), ("ACD_HEIGHT", "--height", "")];

fn main() {
    for (var, ..) in ENV_OPTIONS {
        let Some(value) = std::env::var_os(var) else { continue };
        // SAFETY: nothing else runs yet to read the environment at the same time.
        if value.is_empty() {
            unsafe { std::env::remove_var(var) };
        } else if let Some(text) = value.to_str().filter(|t| t.contains(' ')) {
            // As in ACD_AGENTS="claude, codex".
            unsafe { std::env::set_var(var, text.split(',').map(str::trim).collect::<Vec<_>>().join(",")) };
        }
    }
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            let _ = e.print();
            if let Some(note) = env_note(&e) {
                eprintln!("\n{note}");
            }
            std::process::exit(e.exit_code());
        }
    };
    let code = match run(cli) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("acd: {e}");
            FAILED
        }
    };
    std::process::exit(code);
}

/// When a bad value came from a variable rather than the command line, says so.
fn env_note(e: &clap::Error) -> Option<String> {
    use clap::error::{ContextKind, ContextValue, ErrorKind};
    if !matches!(e.kind(), ErrorKind::InvalidValue | ErrorKind::ValueValidation) {
        return None;
    }
    let Some(ContextValue::String(arg)) = e.get(ContextKind::InvalidArg) else { return None };
    let given: Vec<String> = std::env::args().skip(1).collect();
    ENV_OPTIONS.iter().find_map(|&(var, long, short)| {
        let value = std::env::var(var).ok()?;
        let typed = given.iter().any(|a| a.starts_with(long) || (!short.is_empty() && a.starts_with(short)));
        (arg.starts_with(long) && !typed).then(|| format!("The value came from {var}={value:?} in the environment."))
    })
}

/// Writes to standard output, stopping quietly if it has been closed, as by head.
fn out(text: &str) {
    let _ = io::stdout().lock().write_all(text.as_bytes());
}

fn run(cli: Cli) -> Result<i32, String> {
    match cli.command {
        Some(Command::Init(init)) if init.install => {
            let shell = init
                .shell
                .or_else(shell::current)
                .ok_or("found no shell to add the function to; name one, as in acd init zsh --install")?;
            out(&shell::install(shell, &init.cmd)?);
            Ok(0)
        }
        Some(Command::Init(init)) => match init.shell {
            Some(shell) => {
                out(&shell::init(shell, &init.cmd)?);
                Ok(0)
            }
            // Read by eval, the steps would run as commands.
            None if !io::stdout().is_terminal() => Err(format!(
                "name the shell, as in eval \"$(acd init {})\"",
                shell::current()
                    .and_then(|s| s.to_possible_value())
                    .map_or("zsh".to_string(), |v| v.get_name().to_string())
            )),
            None => {
                shell::init(Shell::Posix, &init.cmd)?;
                out(&shell::setup(&init.cmd));
                Ok(0)
            }
        },
        Some(Command::Completions { shell }) => {
            let mut script = Vec::new();
            clap_complete::generate(shell, &mut Cli::command(), "acd", &mut script);
            let _ = io::stdout().lock().write_all(&script);
            Ok(0)
        }
        Some(Command::Agents) => {
            list_agents();
            Ok(0)
        }
        Some(Command::Config(c)) => config_command(&c),
        None => pick(cli.pick),
    }
}

fn pick(p: Pick) -> Result<i32, String> {
    // Only here, so that a mistake in it can't stop `acd init` in a shell's startup.
    config::set(config::load()?);
    let settings = config::get();
    let mut agents = match (&settings.agents, p.agents.is_empty()) {
        (_, false) => p.agents.clone(),
        (Some(agents), true) => agents.clone(),
        (None, true) => Agent::ALL.to_vec(),
    };
    agents.sort();
    agents.dedup();
    let range = when::Range::new(p.since.as_ref(), p.until.as_ref(), p.on.as_ref(), &TimeZone::system())?;
    if range.start.is_some_and(|s| s > Timestamp::now()) {
        return Err("that time is still to come, so no session can match".into());
    }
    let project = match (&p.project, p.here) {
        (Some(dir), _) => Some(Filter::project(dir)?),
        (None, true) => Some(Filter::project(Path::new("."))?),
        (None, false) => None,
    };
    let filter = Filter { range, project };
    let sessions: Vec<Session> = agents::scan_all(&agents).into_iter().filter(|s| filter.keep(s)).collect();

    let query = p.query.join(" ");
    let interactive = !(p.latest || p.list || p.json);
    let deep = p.messages || settings.messages == Some(true);
    let action = if p.resume {
        Action::Resume
    } else if p.read {
        Action::Read
    } else if p.id {
        Action::Id
    } else if let Some(dest) = p.to {
        Action::Go(dest)
    } else {
        settings.action.unwrap_or(Action::Go(Dest::Files))
    };
    let dest = match (p.to, action) {
        (Some(dest), _) | (None, Action::Go(dest)) => dest,
        _ => Dest::Files,
    };
    let mut matched = sessions.clone();
    // For each matched session, the message that matched, when searching messages.
    let mut hits: Vec<Option<Hit>> = Vec::new();
    if deep && !query.is_empty() && (!interactive || p.select_1) {
        let words = messages::Word::parse(&query);
        let texts = messages::read_all(&matched);
        let found: Vec<Option<Option<Hit>>> =
            texts.iter().zip(&matched).map(|(t, s)| t.find(&words, &Haystack::new(s).text)).collect();
        let mut keep = found.iter().map(Option::is_some);
        matched.retain(|_| keep.next().unwrap_or(false));
        hits = found.into_iter().flatten().collect();
    } else if !query.is_empty() {
        let mut q = Query::exact(&query);
        matched.retain(|s| q.matches(&Haystack::new(s)));
    }
    let limit = p.limit;
    if let Some(n) = limit {
        matched.truncate(n);
        hits.truncate(n);
    }

    if p.list || p.json {
        if p.json {
            print_json(&matched, &hits, dest)
        } else {
            print_table(&matched, &hits, dest, settings.status != Some(false))
        }
        return Ok(if matched.is_empty() { 1 } else { 0 });
    }
    if sessions.is_empty() || (!interactive && matched.is_empty()) {
        eprintln!("acd: {}", nothing_found(&agents, sessions.is_empty(), &p));
        return Ok(1);
    }
    let (session, action, copy) = if p.latest || (p.select_1 && matched.len() == 1) {
        (&matched[0], action, p.copy)
    } else {
        let options = picker::Options {
            action,
            deep,
            limit,
            height: p.height.or(settings.height).unwrap_or_default(),
            icons: settings.icons.unwrap_or_default().resolve(),
            status: settings.status != Some(false),
            preview: settings.preview == Some(true),
            mouse: settings.mouse != Some(false),
        };
        match picker::pick(&sessions, &query, &options)? {
            Outcome::Chosen(i, action) => (&sessions[i], action, p.copy),
            Outcome::Copy(i, action) => (&sessions[i], action, true),
            Outcome::Cancelled => return Ok(CANCELLED),
        }
    };
    let cd_file = util::env_dir(CD_FILE);
    if copy {
        let (text, what) = result_of(session, action)?;
        actions::copy(&text)?;
        eprintln!("acd: copied {what}");
        return Ok(0);
    }
    // With --print, or when output goes to a pipe or a file, acd prints what it would give
    // rather than doing it. The shell function names a file only when the shell will read it.
    if p.print || (cd_file.is_none() && !io::stdout().is_terminal()) {
        let (text, _) = result_of(session, action)?;
        out(&text);
        if !text.ends_with('\n') {
            out("\n");
        }
        return Ok(0);
    }
    match action {
        Action::Go(dest) => {
            let dir = session.open(dest)?;
            go(&dir, cd_file.as_deref(), true)?;
            Ok(0)
        }
        Action::Resume => {
            let (code, dir) = actions::resume(session)?;
            if let Some(dir) = dir {
                go(&dir, cd_file.as_deref(), false)?;
            }
            Ok(code)
        }
        Action::Read => actions::read(session),
        Action::Id => {
            out(&format!("{}\n", session.id));
            Ok(0)
        }
    }
}

/// What `action` gives for the session as text, to copy or print, and what to call it.
fn result_of(s: &Session, action: Action) -> Result<(String, String), String> {
    Ok(match action {
        Action::Go(dest) => {
            let dir = s.open(dest)?;
            (dir.display().to_string(), util::tilde(&dir))
        }
        Action::Resume => {
            let cmd =
                s.resume_command().ok_or_else(|| format!("ayyceedee can't resume {} sessions", s.agent.product()))?;
            let mut text = actions::shell_words(&cmd);
            if let Some(cwd) = &s.cwd {
                text = format!("cd {} && {text}", actions::shell_words(&[cwd.display().to_string()]));
            }
            (text.clone(), text)
        }
        Action::Read => {
            let text = actions::conversation(s, None, false)?;
            (text, "the conversation".to_string())
        }
        Action::Id => (s.id.clone(), s.id.clone()),
    })
}

fn config_command(c: &cli::ConfigCommand) -> Result<i32, String> {
    let path = config::path().ok_or("found no directory for ayyceedee's config file")?;
    let shown = util::tilde(&path);
    if c.path {
        out(&format!("{}\n", path.display()));
        return Ok(0);
    }
    if !c.create && !c.edit {
        out(&config::template());
        return Ok(0);
    }
    if !path.exists() {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", util::tilde(dir)))?;
        }
        // Not overwriting one made since.
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| format!("could not create {shown}: {e}"))?;
        file.write_all(config::template().as_bytes()).map_err(|e| format!("could not write {shown}: {e}"))?;
        eprintln!("acd: created {shown}");
    } else if c.create {
        eprintln!("acd: {shown} is already there; acd config prints a file with every setting to compare");
    }
    if c.edit {
        return actions::edit(&path);
    }
    Ok(0)
}

/// The variable through which the shell function names the file to write the directory to.
pub const CD_FILE: &str = "ACD_CD_FILE";

/// Has the shell function go to `dir`, or without it, prints `dir` if `print`.
fn go(dir: &Path, cd_file: Option<&Path>, print: bool) -> Result<(), String> {
    match cd_file {
        Some(file) => std::fs::write(file, dir.as_os_str().as_encoded_bytes())
            .map_err(|e| format!("could not write {}: {e}", file.display()))?,
        None if print => {
            let mut out = io::stdout();
            let _ = out.write_all(dir.as_os_str().as_encoded_bytes());
            let _ = out.write_all(b"\n");
            if out.is_terminal() {
                eprintln!("acd: printed the directory, as ayyceedee can't change your shell's; {}", setup_hint());
            }
        }
        None => {}
    }
    Ok(())
}

/// How to set up the shell function. $SHELL is the login shell, which may not be this one.
fn setup_hint() -> String {
    "to have it do that, add its function to your shell with acd init --install".into()
}

fn nothing_found(agents: &[Agent], none_at_all: bool, p: &Pick) -> String {
    let filtered = p.since.is_some() || p.until.is_some() || p.on.is_some() || p.project.is_some() || p.here;
    if none_at_all && !filtered {
        let names: Vec<&str> = agents.iter().map(|a| a.name()).collect();
        format!("no sessions found for {}; `acd agents` shows where ayyceedee looks", names.join(", "))
    } else {
        "no sessions match".into()
    }
}

/// The sessions in columns, cut to fit the terminal: long directories at the start and long
/// titles at the end. Through a pipe, one session to a line, with fields separated by tabs.
fn print_table(sessions: &[Session], hits: &[Option<Hit>], dest: Dest, status: bool) {
    if !io::stdout().is_terminal() {
        return print_tabs(sessions, hits, dest);
    }
    let now = Timestamp::now();
    let width = ratatui::crossterm::terminal::size()
        .ok()
        .map(|(w, _)| w as usize)
        .filter(|&w| w > 0)
        .or_else(|| std::env::var("COLUMNS").ok()?.parse().ok().filter(|&w: &usize| w > 0));
    let rows: Vec<[String; 4]> = sessions
        .iter()
        .map(|s| {
            let h = Haystack::new(s);
            let mark = if status { format!("{} ", picker::running_mark(s.running).0) } else { String::new() };
            [h.agent, format!("{mark}{}", when::ago(s.updated, now)), h.place, h.title]
        })
        .collect();
    let w = |i: usize| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0);
    let (w0, w1) = (w(0), w(1));
    let said = hits.iter().any(Option::is_some);
    let w2 = width.map_or(w(2), |width| w(2).min(width / if said { 5 } else { 3 }));
    let mut out = io::stdout().lock();
    for (i, [agent, age, place, title]) in rows.iter().enumerate() {
        let place = picker::fit_left(place, w2);
        let mut line = format!("{agent:<w0$}  {age:>w1$}  {place:<w2$}  ");
        let room = width.map_or(usize::MAX, |width| width.saturating_sub(line.chars().count()));
        match hits.get(i).and_then(Option::as_ref) {
            Some(hit) => {
                let title = picker::fit_right(title, (room / 4).max(12));
                let who = if hit.user { "  you: ".to_string() } else { format!("  {}: ", agent) };
                let left = room.saturating_sub(title.chars().count() + who.len());
                let said = hit.snippet(if width.is_some() { left } else { 160 }).0;
                line.push_str(&format!("{title}{who}{said}"));
            }
            None => line.push_str(&picker::fit_right(title, room)),
        }
        if writeln!(out, "{}", line.trim_end()).is_err() {
            return;
        }
    }
}

/// For other programs: agent, ID, when it was last active, the directory for `dest`, title, and
/// what was said that matched.
fn print_tabs(sessions: &[Session], hits: &[Option<Hit>], dest: Dest) {
    let clean = |t: &str| t.replace(['\t', '\n', '\r'], " ");
    let mut out = io::stdout().lock();
    for (i, s) in sessions.iter().enumerate() {
        let dir = s.dir(dest).map(|(_, dir)| dir.display().to_string()).unwrap_or_default();
        let mut line = format!("{}\t{}\t{:.3}\t{dir}\t{}", s.agent.name(), s.id, s.updated, clean(&s.title));
        if let Some(hit) = hits.get(i).and_then(Option::as_ref) {
            line.push('\t');
            line.push_str(&clean(&hit.line));
        }
        if writeln!(out, "{line}").is_err() {
            return;
        }
    }
}

fn print_json(sessions: &[Session], hits: &[Option<Hit>], dest: session::Dest) {
    #[derive(serde::Serialize)]
    struct Entry<'a> {
        #[serde(flatten)]
        session: &'a Session,
        dir: Option<&'a Path>,
        #[serde(skip_serializing_if = "Option::is_none")]
        resume: Option<Vec<String>>,
        #[serde(rename = "match", skip_serializing_if = "Option::is_none")]
        hit: Option<Said<'a>>,
    }
    #[derive(serde::Serialize)]
    struct Said<'a> {
        from: &'static str,
        text: &'a str,
    }
    let mut out = io::stdout().lock();
    for (i, s) in sessions.iter().enumerate() {
        let hit = hits
            .get(i)
            .and_then(Option::as_ref)
            .map(|h| Said { from: if h.user { "you" } else { "agent" }, text: &h.line });
        let entry = Entry { session: s, dir: s.dir(dest).map(|(_, dir)| dir), resume: s.resume_command(), hit };
        if serde_json::to_writer(&mut out, &entry).is_err() || writeln!(out).is_err() {
            return;
        }
    }
}

fn list_agents() {
    let now = Timestamp::now();
    let found: Vec<(Agent, Vec<Session>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = Agent::ALL.iter().map(|&a| (a, scope.spawn(move || agents::scan(a)))).collect();
        handles.into_iter().map(|(a, h)| (a, h.join().unwrap_or_default())).collect()
    });
    let mut text = String::new();
    for (agent, sessions) in found {
        let newest = sessions.iter().map(|s| s.updated).max();
        let active = |t: Timestamp| match when::ago(t, now).as_str() {
            "now" => "just now".to_string(),
            ago => format!("{ago} ago"),
        };
        let summary = match (sessions.len(), newest) {
            (0, _) | (_, None) => "no sessions".to_string(),
            (1, Some(t)) => format!("1 session, active {}", active(t)),
            (n, Some(t)) => format!("{n} sessions, newest active {}", active(t)),
        };
        let command = agent.command();
        let installed = if util::on_path(command) { "installed" } else { "not installed" };
        text.push_str(&format!("{:<9} {:<19} {summary}; {command} {installed}\n", agent.name(), agent.product()));
        for loc in agents::locations(agent) {
            let missing = if loc.path.exists() { "" } else { "  (none)" };
            text.push_str(&format!("{:<9} {:<19} {:<12} {}{missing}\n", "", "", loc.what, util::tilde(&loc.path)));
        }
    }
    out(&text);
}
