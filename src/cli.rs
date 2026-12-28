use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use crate::picker::Height;
use crate::session::{Agent, Dest};
use crate::shell::Shell;
use crate::when::When;

const SHORT_HELP: &str = "\
Setup: add the acd function to your shell, so that it can change the shell's directory.
`acd init --install` adds it, and `acd init` says how to add it yourself, as in
eval \"$(acd init zsh)\" in ~/.zshrc.

In the picker: type to filter, tab to choose what enter does, ctrl-r to resume, ctrl-y to
copy, ctrl-/ to preview the conversation, ctrl-s to search what was said too, esc to cancel.

acd --help says more: actions, keys, matching, times, agents, settings and examples.";

const LONG_HELP: &str = r#"Setup: a program can't change its shell's directory, so add the acd function to your shell:
  bash        eval "$(acd init bash)"         in ~/.bashrc
  zsh         eval "$(acd init zsh)"          in ~/.zshrc
  fish        acd init fish | source          in ~/.config/fish/config.fish
  nushell     acd init nushell | save -f ~/.config/nushell/acd.nu, then source it in config.nu
  powershell  acd init powershell | Out-String | Invoke-Expression    in $PROFILE
  posix       eval "$(acd init posix)"        for dash, ksh and other POSIX shells
acd init --install adds the line for the shell you're in. Without the function, ayyceedee
prints the directory, for cd "$(acd)". acd completions SHELL prints completions for bash, zsh,
fish, elvish or powershell, to save where your shell loads them.

What enter does (--to, --resume, --read, --id; tab and shift-tab in the picker):
  files     go to the session's scratch or artifact directory, made if it is missing; for
            agents that keep none, the directory the session ran in
  state     go to where the agent keeps the session's transcript and other records
  cwd       go to the directory the session ran in
  memory    go to where the agent keeps what it remembers between sessions: for the session's
            project, or if it has nothing for that, for all your projects
  resume    run the session's agent on it, in the directory it ran in, and stay there when
            the agent exits
  read      show the session's conversation in your pager
  id        print the session's ID
With --copy, or ctrl-y in the picker, ayyceedee copies what enter would give instead: the
directory, the command that resumes the session, the conversation, or the ID. With --print,
or when its output goes to a pipe or a file, it prints that instead.

Keys: up/down or ctrl-p/ctrl-n to move, page up/down to move a page, tab and shift-tab to
choose what enter does, ctrl-r to resume, ctrl-y to copy, ctrl-/ to show or hide the preview
of the conversation, shift-up/down to scroll it, ctrl-s to search what was said too, ctrl-u
and ctrl-w to delete, esc or ctrl-c to cancel (exit status 130). The mouse wheel moves
through the list, or scrolls the preview when over it; a click selects a session, and a
double click does what enter does.

In the list, ● marks a session its agent is working on now, ○ one that is waiting for you, and
◎ one that is open, and the line at the bottom says so of the selected session in words.
Claude Code and Copilot say which of their sessions are open.

Matching: the picker matches the agent, directory, title and ID of each session, each word
fuzzily, as in fzf; 'word matches exactly and !word leaves out what matches. Directories match
as shown (~/src/app) and in full (/home/you/src/app). In searching messages (--messages or
ctrl-s), and with --latest, --select-1, --list and --json, each word must appear exactly.
Lower case words match either case; a word with a capital letter matches only that case.

Times (--since, --until, --on):
  30m, 2h, 3d, 1w, "2 weeks", 1mo, "last week"    that long ago
  today, yesterday, monday, "last friday"         that day; --until takes in the whole day
  2026-12-01, "2026-12-01 14:30", 14:30           that date or time, in local time; a time
                                                  alone is its most recent occurrence
A session counts if it was active in the range: --since keeps those active since then,
--until those that started before then. --on takes a day, or the day of a time or span.

Agents (-a):
  claude    Claude Code         ~/.claude/projects; scratchpads in <tmp>/claude-<uid>
  codex     Codex CLI           ~/.codex/sessions
  copilot   GitHub Copilot CLI  ~/.copilot/session-state/<id>, with files/ for its output
  opencode  OpenCode            ~/.local/share/opencode
  gemini    Gemini CLI          ~/.gemini/tmp/<project>, with a directory for each session
  qwen      Qwen Code           ~/.qwen/projects
  goose     Goose               ~/.local/share/goose/sessions
  cursor    Cursor CLI          ~/.cursor/chats
  crush     Crush               <project>/.crush, listed in ~/.local/share/crush
  droid     Factory Droid       ~/.factory/sessions
  pi        Pi                  ~/.pi/agent/sessions
  kiro      Kiro CLI            ~/.kiro/sessions
acd agents shows where it looks on this machine and what it found.

Through a pipe, --list prints a line for each session with these fields separated by tabs:
agent, ID, when it was last active, the directory for --to, title, and with --messages what
was said that matched. --json gives every field.

ayyceedee exits with 1 when no session matches, 2 for an error, 130 when the picker is
cancelled, and after --resume with the agent's status.

Searching messages keeps a copy of their text in ~/.cache/ayyceedee/messages, readable only by
you, so that it needn't read unchanged transcripts again.

Settings: ~/.config/ayyceedee/config.toml, or the file $ACD_CONFIG names, can set what enter
does at first, the agents, the picker's height, the preview, the mouse, icons for agents, the
marks for open sessions, message search and its cache, and the commands that resume sessions.
acd config --create makes it with every setting commented out, and acd config --edit opens it.
Options and ACD_* variables come before it.

Examples:
  acd                         choose a session and go to its scratch directory
  acd -L                      go to the newest session's, without asking
  acd -H                      only sessions that ran in this directory or below it
  acd -a claude,copilot -s 2d only Claude Code and Copilot sessions from the last two days
  acd --on yesterday -t cwd   go to where one of yesterday's sessions ran
  acd -L -t state             go to where the newest session's transcript is
  acd -L -H -t memory         go to what an agent remembers about this directory's project
  acd -m webhook              find the sessions in which a webhook came up
  acd -r -L -H                resume the newest session that ran in this directory
  acd --id -c -L -a codex     copy the ID of the newest Codex session
  acd -l | cut -f2            the IDs of all the sessions
  acd -l -s monday            list this week's sessions
  acd --json -a codex         the Codex sessions as JSON lines"#;

#[derive(Parser, Debug)]
#[command(
    name = "acd",
    version,
    about = "cd into your coding agents' sessions: their scratch, state, working and memory directories",
    long_about = "cd into your coding agents' sessions: their scratch, state, working and memory directories.\n\n\
        ayyceedee lists the sessions of Claude Code, Codex, GitHub Copilot CLI, OpenCode, Gemini CLI, \
        Qwen Code, Goose, Cursor CLI, Crush, Factory Droid, Pi and Kiro CLI on this machine, \
        newest first. Choose one to go to one of its directories, resume it in its agent, or \
        read its conversation.",
    override_usage = "acd [OPTIONS] [QUERY]...\n       acd <COMMAND>",
    after_help = SHORT_HELP,
    after_long_help = LONG_HELP,
    args_conflicts_with_subcommands = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,

    #[command(flatten)]
    pub pick: Pick,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Print the shell function that lets ayyceedee change your shell's directory, or add it to
    /// your shell's startup file
    Init(Init),
    /// Print a completion script for a shell
    Completions {
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
    /// List the agents ayyceedee knows, where they keep their sessions and how many there are here
    Agents,
    /// Print a config file with every setting commented out, or create or edit yours
    Config(ConfigCommand),
}

#[derive(Args, Debug)]
#[command(after_help = "With none of these, acd config prints a file with every setting commented out.")]
pub struct ConfigCommand {
    /// Print where ayyceedee looks for its config file
    #[arg(long, conflicts_with_all = ["create", "edit"])]
    pub path: bool,

    /// Create the config file, and its directory, with every setting commented out, if it isn't
    /// there yet
    #[arg(long)]
    pub create: bool,

    /// Open the config file in $VISUAL or $EDITOR, creating it first if it isn't there yet
    #[arg(long)]
    pub edit: bool,
}

#[derive(Args, Debug)]
#[command(after_help = crate::shell::SETUP)]
pub struct Init {
    /// The shell to print the function for. Without it, ayyceedee says what to add to the
    /// startup file of the shell it was run from
    #[arg(value_enum)]
    pub shell: Option<Shell>,

    /// Add the line that sets up the function to the shell's startup file, if the file doesn't
    /// run acd init already
    #[arg(long)]
    pub install: bool,

    /// Name the function NAME instead of acd
    #[arg(long, value_name = "NAME", default_value = "acd")]
    pub cmd: String,
}

#[derive(Args, Debug)]
pub struct Pick {
    /// Text to look for in the agent, directory, title and ID of sessions, and with --messages
    /// in what was said. The picker starts with it typed; --latest, --select-1, --list and
    /// --json take only the sessions it matches
    #[arg(value_name = "QUERY")]
    pub query: Vec<String>,

    /// Only these agents' sessions: claude, codex, copilot, opencode, gemini, qwen, goose,
    /// cursor, crush, droid, pi or kiro. Separate them with commas, or repeat the option
    #[arg(
        short,
        long = "agent",
        value_name = "AGENT",
        value_enum,
        value_delimiter = ',',
        env = "ACD_AGENTS",
        hide_possible_values = true
    )]
    pub agents: Vec<Agent>,

    /// Which of the session's directories to go to: files (the default), state, cwd
    /// or memory
    #[arg(short, long, value_enum, env = "ACD_TO", value_name = "WHERE", hide_possible_values = true)]
    pub to: Option<Dest>,

    /// Only sessions active since WHEN, such as 2h, 3d, monday or 14:30
    #[arg(short, long, value_name = "WHEN", value_parser = When::parse)]
    pub since: Option<When>,

    /// Only sessions that started before WHEN
    #[arg(short, long, value_name = "WHEN", value_parser = When::parse)]
    pub until: Option<When>,

    /// Only sessions active on DAY, such as today, yesterday, friday or 2026-12-01
    #[arg(long, value_name = "DAY", value_parser = When::parse_day)]
    pub on: Option<When>,

    /// Only sessions that ran in DIR or a directory below it
    #[arg(short, long, value_name = "DIR")]
    pub project: Option<PathBuf>,

    /// Only sessions that ran in this directory or one below it
    #[arg(short = 'H', long, conflicts_with = "project")]
    pub here: bool,

    /// Take the newest matching session without asking
    #[arg(short = 'L', long)]
    pub latest: bool,

    /// Take the matching session without asking when only one matches
    #[arg(short = '1', long)]
    pub select_1: bool,

    /// Print the matching sessions instead of choosing one
    #[arg(short, long, conflicts_with_all = ["latest", "select_1"])]
    pub list: bool,

    /// Print the matching sessions as JSON, one per line
    #[arg(long, conflicts_with_all = ["latest", "select_1", "list"])]
    pub json: bool,

    /// Also look for QUERY in what was said in sessions: your prompts and the agents' replies.
    /// In the picker, ctrl-s turns this on and off
    #[arg(short, long)]
    pub messages: bool,

    /// Resume the chosen session in its agent, in the directory it ran in. When the agent
    /// exits, the shell function leaves you in that directory
    #[arg(short, long, conflicts_with_all = ["list", "json", "read"])]
    pub resume: bool,

    /// Show the chosen session's conversation
    #[arg(long, conflicts_with_all = ["list", "json"])]
    pub read: bool,

    /// Print the chosen session's ID
    #[arg(long, conflicts_with_all = ["list", "json", "resume", "read"])]
    pub id: bool,

    /// Copy to the clipboard instead: the directory, or with --resume the command that resumes
    /// the session, with --read the conversation, with --id the ID
    #[arg(short, long, conflicts_with_all = ["list", "json"])]
    pub copy: bool,

    /// Print what --copy would copy, instead of going there or doing it. ayyceedee does this
    /// anyway when its output goes to a pipe or a file, as in $(acd -r)
    #[arg(short = 'P', long, conflicts_with_all = ["list", "json", "copy"])]
    pub print: bool,

    /// Show at most N sessions
    #[arg(short = 'n', long, value_name = "N", value_parser = at_least_one)]
    pub limit: Option<usize>,

    /// How many sessions the picker shows (20), or how much of the terminal it takes, as in
    /// 50%; 100% fills it
    #[arg(long, value_name = "HEIGHT", env = "ACD_HEIGHT")]
    pub height: Option<Height>,
}

fn at_least_one(s: &str) -> Result<usize, String> {
    s.parse().ok().filter(|&n| n > 0).ok_or_else(|| "expected a number of sessions, 1 or more".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("acd").chain(args.iter().copied()))
    }

    #[test]
    fn parses() {
        let cli = parse(&["-a", "claude,codex", "-a", "gh", "-s", "2d", "rust", "cli"]).unwrap();
        assert_eq!(cli.pick.agents, vec![Agent::Claude, Agent::Codex, Agent::Copilot]);
        assert_eq!(cli.pick.query, vec!["rust", "cli"]);
        assert!(cli.pick.since.is_some());
        assert_eq!(cli.pick.to, None);
        assert_eq!(parse(&["-t", "cwd"]).unwrap().pick.to, Some(Dest::Cwd));
        assert_eq!(parse(&["-t", "memory"]).unwrap().pick.to, Some(Dest::Memory));
        assert!(parse(&["--id", "-r"]).is_err());
        assert!(matches!(parse(&["init", "zsh"]).unwrap().command, Some(Command::Init(_))));
        assert!(matches!(parse(&["agents"]).unwrap().command, Some(Command::Agents)));
        assert!(parse(&["-L", "-l"]).is_err());
        assert!(parse(&["-H", "-p", "/tmp"]).is_err());
        assert!(parse(&["-s", "whenever"]).is_err());
        assert!(parse(&["-a", "nope"]).is_err());
        assert!(parse(&["--height", "0"]).is_err());
    }

    #[test]
    fn help_builds() {
        use clap::CommandFactory;
        Cli::command().debug_assert();
    }
}
