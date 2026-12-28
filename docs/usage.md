# Using ayyceedee

## Setup

A program can't change its shell's directory, so `acd` in your shell is a function that runs the `acd` program and changes to the directory it chooses. `acd init --install` adds it to the startup file of the shell you run it in, and `acd init SHELL --install` to that shell's. To add it yourself, `acd init` with no shell prints the line and the file for the shell you run it in:

```sh
eval "$(acd init zsh)"                                        # ~/.zshrc
eval "$(acd init bash)"                                       # ~/.bashrc
acd init fish | source                                        # ~/.config/fish/config.fish
acd init nushell | save -f ~/.config/nushell/acd.nu           # then `source acd.nu` in config.nu
acd init powershell | Out-String | Invoke-Expression          # $PROFILE
eval "$(acd init posix)"                                      # dash, ksh and other POSIX shells
```

`--cmd NAME` names the function something else, as in `acd init zsh --cmd ad`.

`--install` appends the line to the file above, creating it if it isn't there. It leaves the file as it is if a line in it already runs `acd init`, so running it twice adds one line. For zsh the file is in `$ZDOTDIR` when that is set, and for fish under `$XDG_CONFIG_HOME`. For nushell, ayyceedee asks `nu` for its config directory, saves the function there as `acd.nu`, and adds `source acd.nu` to config.nu. For PowerShell, it asks `pwsh`, or on Windows `powershell` without it, where `$PROFILE` is. For POSIX shells, it adds the line to the file `$ENV` names, and stops with an error when `ENV` is not set.

Without the function, ayyceedee prints the directory, so `cd "$(acd)"` works too. In bash, zsh, fish and POSIX shells the function does the same when its output is captured, so `dir=$(acd -L)` works with it installed. In nushell, the function's output can't be piped.

`acd completions SHELL` prints a completion script for bash, zsh, fish, elvish or PowerShell. Save it where your shell loads completions from, such as `~/.local/share/bash-completion/completions/acd`, a directory in zsh's `$fpath` as `_acd`, or `~/.config/fish/completions/acd.fish`.

## The picker

The picker lists sessions newest first, with each session's agent, how long ago it was active, the directory it ran in and its title. It shows 20 at a time; `--height` or the `height` setting changes that, to a number of sessions or a percentage of the terminal, and `100%` fills the screen.

A mark beside the agent shows sessions that are open in their agents now: ● for one the agent is working on, ○ for one that is waiting for you, and ◎ for one that is open, doing whatever it is doing. Claude Code and Copilot say which of their sessions are open; the other agents don't, so their sessions get no mark. The line at the bottom says the same of the selected session in words, such as "Claude Code is waiting for you", or only "waiting for you" on a terminal narrower than 120 columns, and "not open" for a Claude Code or Copilot session that isn't. `status = false` turns the marks and the words off.

Ctrl-/ shows the selected session's conversation beside the list, with its title, ID, directory and times, or over the list on a narrow terminal. Shift-Up and Shift-Down scroll it. When searching what was said, it opens at the message that matched, with the match highlighted. `preview = true` shows it from the start.

| Keys | |
|---|---|
| Up, Down, Ctrl-P, Ctrl-N, Ctrl-K, Ctrl-J | move |
| Page Up, Page Down | move a page |
| Tab, Shift-Tab | choose what Enter does |
| Enter | do it |
| Ctrl-R | resume the session |
| Ctrl-Y | copy what Enter would give |
| Ctrl-/ | show or hide the preview of the conversation |
| Shift-Up, Shift-Down, Shift-Page Up, Shift-Page Down | scroll the preview |
| Ctrl-S | search what was said too, or stop |
| Esc, Ctrl-C, Ctrl-G | cancel, with exit status 130 |
| Ctrl-U, Ctrl-W, Ctrl-A, Ctrl-E | edit the query |

The mouse works as in fzf. The wheel moves through the list, or scrolls the preview when the pointer is over it. A click selects a session, or moves the cursor in the query, and a double click does what Enter does. While ayyceedee has the mouse, most terminals select text when you hold Shift. `mouse = false` leaves the mouse to the terminal.

The line at the bottom shows what Enter will do: the directory, the command that resumes the session, or its ID. It says when a directory is gone or when the agent isn't installed, and then Enter does nothing.

## Actions

| Action | Option | Enter | Copied by Ctrl-Y or `--copy`, printed by `--print` |
|---|---|---|---|
| `files` | `-t files`, the default | goes to the session's scratch or artifact directory | its path |
| `state` | `-t state` | goes to where the agent keeps the session's transcript and other records | its path |
| `cwd` | `-t cwd` | goes to the directory the session ran in | its path |
| `memory` | `-t memory` | goes to where the agent keeps what it remembers between sessions | its path |
| `resume` | `-r` | runs the agent on the session | `cd DIR && COMMAND` |
| `read` | `--read` | shows the conversation in `$PAGER` or `less` | the conversation |
| `id` | `--id` | prints the session's ID | the ID |

- `files` makes the directory if it doesn't exist yet, as Claude Code does, private to you. For agents that keep none, it is the directory the session ran in.
- `memory` is the agent's memory of the project the session ran in, or if it has saved none, what it remembers for all your projects. When it has saved neither, or keeps no memory directory, Enter does nothing, and `acd -L -t memory` stops with an error. [how-it-works.md](how-it-works.md#memory-directories) says where each agent's is.
- `resume` runs the agent in the directory the session ran in. When the agent exits, the shell function leaves you in that directory, and ayyceedee exits with the agent's status. Ctrl-C goes to the agent, as it would if you had run it yourself. The `resume` setting changes the command for an agent.
- `read` shows your prompts and the agent's replies, without tool calls, tool output or reasoning. Through a pipe, it prints them.

The `action` setting chooses which one Enter does when the picker opens, and what `--latest` and `--select-1` do.

## In scripts and pipes

When ayyceedee's output goes to a pipe or a file, it prints what Enter would give rather than doing it, as the last column of the table above shows: a directory, the command that resumes the session, the conversation or the ID. So `cd "$(acd)"` goes to a directory, `$(acd -r -L)` gives the command rather than running the agent, and `acd --read | less` pages the conversation. `-P`/`--print` does the same on a terminal. With the shell function installed, `$(acd ...)` works the same way.

The picker still shows when the output goes elsewhere, drawn on the terminal; `--latest`, `--select-1`, `--list` and `--json` need no terminal at all.

On a terminal, `--list` prints columns cut to fit. Through a pipe, it prints a line for each session with these fields separated by tabs, and nothing cut:

1. agent, such as `claude`
2. session ID
3. when it was last active, in UTC, such as `2026-12-14T06:59:53.096Z`
4. the directory for `--to`, the scratch or artifact directory by default; empty for `-t memory` when there is none
5. title, with tabs and line breaks turned into spaces
6. with `--messages`, what was said that matched

`--json` prints a JSON object for each session, one to a line, with every field: `agent`, `id`, `title`, `cwd`, `created`, `updated`, `files`, `state`, `memory`, `transcript`, `running`, `dir`, `resume` (the command, as a list of words) and `match`.

```sh
acd -l -a codex -s 1w | cut -f2               # the IDs of this week's Codex sessions
acd -l -t cwd | cut -f4 | sort -u             # every directory a session ran in
acd --json | jq -r '.memory // empty' | sort -u   # every memory directory they have
acd --json | jq -r 'select(.running) | .id'   # the sessions open now
```

## Copying

Copying uses `pbcopy` on macOS, `clip.exe` on Windows and in WSL, and `wl-copy`, `xclip` or `xsel` on Linux. Without those, as over ssh, ayyceedee asks the terminal to copy with an OSC 52 escape sequence. Most terminals allow that; tmux allows it with `set -g set-clipboard on`.

## Matching

Typing in the picker filters sessions as fzf does: words match fuzzily, `'word` matches exactly and `!word` leaves out what matches. The text it matches is the agent, the directory (as shown, `~/src/app`, and in full), the title and the session ID. The best matches come first.

`--latest`, `--select-1`, `--list` and `--json` match each word of the query exactly, so a loose fuzzy match can't send you somewhere unexpected.

A word in lower case matches either case, and a word with a capital letter matches only that case.

## Searching what was said

`-m`/`--messages`, or Ctrl-S in the picker, looks for the query in what was said in each session as well: your prompts and the agents' replies. Each word must appear exactly, either there or in what the picker shows. A session found by what was said shows the message that matched, and `--list` and `--json` show it too.

The first search reads every transcript, which for a few gigabytes of them takes a second or two. ayyceedee keeps the text in a cache, readable only by you, and after that reads only the transcripts that have changed. It is in `~/.cache/ayyceedee/messages`, `~/Library/Caches/ayyceedee/messages` on macOS or `%LOCALAPPDATA%\ayyceedee\messages` on Windows. Delete it whenever you like, or turn it off with `cache = false`.

## Times

`--since`, `--until` and `--on` take:

- a span back from now: `30m`, `2h`, `3d`, `1w`, `"2 weeks"`, `1mo`, `"90 minutes ago"`, `"last week"`
- a day: `today`, `yesterday`, `monday` (the most recent one), `"last friday"`, `2026-12-01`
- a time, in local time: `14:30` (the most recent 14:30), `"2026-12-01 14:30"`, or RFC 3339

A session counts if it was active at some point in the range: `--since` keeps sessions active since then, and `--until` keeps sessions that started before then. A day given to `--until` takes in the whole day. `--on DAY` is the same as `--since DAY --until DAY`, and given a span or a time it takes the day that falls on.

## Settings

ayyceedee reads `config.toml` in `$XDG_CONFIG_HOME/ayyceedee`, which is `~/.config/ayyceedee` unless you've moved it, or `%APPDATA%\ayyceedee` on Windows. `ACD_CONFIG` names another file.

```sh
acd config --edit      # open it in $VISUAL or $EDITOR, creating it first if it isn't there
acd config --create    # create it, and its directory, if it isn't there
acd config --path      # where it is
acd config             # print a file with every setting commented out
```

Created by ayyceedee, it has every setting commented out:

```toml
# What enter does in the picker at first, and what --latest does: files, state, cwd,
# memory, resume, read or id.
action = "files"

# Which agents' sessions to list, all of them if not set.
agents = ["claude", "codex", "copilot"]

# How many sessions the picker shows, or how much of the terminal it takes, as in "50%".
height = 20

# Whether the picker starts out searching what was said in sessions too.
messages = false

# Whether the picker starts with the preview of the conversation shown.
preview = false

# Whether the picker takes the mouse: the wheel moves through the list or scrolls the
# preview, a click selects a session and a double click does what enter does. Most
# terminals still select text with Shift held; false leaves the mouse to the terminal.
mouse = true

# How the picker shows agents: with icons from a Nerd Font when the terminal seems to have
# one, and by name otherwise ("auto"); always with Nerd Font icons ("nerd"); with symbols
# that most fonts have ("unicode"); or by name ("none").
icons = "auto"

# Whether to mark sessions that are open in their agents now: ● working, ○ waiting for you,
# ◎ open. Claude Code and Copilot say which of their sessions are open.
status = true

# Whether to keep the text of messages, so that searching them again is quick.
cache = true

# Commands to resume sessions with, for agents you run with options of your own. {id} is
# the session's ID, {file} its transcript and {cwd} the directory it ran in.
[resume]
claude = "claude --resume {id} --permission-mode plan"
```

Options on the command line and `ACD_*` variables come before the file. Only listing and choosing sessions read it, so a mistake in it stops those with an error but can't break `acd init` in your shell's startup.

With Nerd Font icons, Claude, Codex and Copilot get their own, which are in Nerd Fonts 3.5 and later (Codex gets OpenAI's). The other agents get one that suits them, such as a sparkle for Gemini, a ghost for Kiro and π for Pi. With an older Nerd Font, or none, they show as boxes.

No terminal tells programs which font it uses, so `icons = "auto"`, the default, guesses, using the [has-nerd-font](https://github.com/sargunv/has-nerd-font) library:

1. `NERD_FONT=1` or `NERD_FONT=0` in the environment settles it.
2. Ghostty, WezTerm, kitty and a few others have Nerd Font symbols built in, so they get icons, though an older version of one may lack the Claude and OpenAI icons. ayyceedee knows them by `TERM_PROGRAM` or `TERM`, and in tmux it asks tmux which terminal it is running in.
3. Otherwise, over SSH, ayyceedee can't tell, and shows names.
4. For Alacritty, iTerm2, Terminal.app, VS Code and Zed, it reads the terminal's settings for the font, and checks whether the font's name says it is a Nerd Font.
5. Terminals built on VTE, such as GNOME Terminal, Ptyxis, Console, Tilix and Terminator, draw a character their font lacks with any installed font that has it. In those, ayyceedee shows icons if fontconfig finds a font with all of them, such as a Nerd Font 3.5 or later, whichever font the terminal is set to.
6. In any other terminal, it shows names.

If it guesses wrong, set `icons = "nerd"` or `icons = "none"`, or `NERD_FONT` in your shell's startup, which some prompts such as Starship read too.

With `icons = "unicode"`, each agent gets a symbol that most fonts have: ✻ Claude, ❀ Codex, ◉ Copilot, ▣ OpenCode, ✦ Gemini, ◈ Qwen, ◍ Goose, ⬢ Cursor, ♥ Crush, ◆ Droid, π Pi and ☁ Kiro. Only Claude's (the symbol Claude Code itself shows) and Gemini's (its sparkle) look like the agents' own.

## Options

| Option | |
|---|---|
| `-a`, `--agent AGENT` | only these agents; separate them with commas or repeat the option (`ACD_AGENTS`) |
| `-t`, `--to WHERE` | `files`, `state`, `cwd` or `memory` (`ACD_TO`) |
| `-s`, `--since WHEN` | sessions active since WHEN |
| `-u`, `--until WHEN` | sessions that started before WHEN |
| `--on DAY` | sessions active on DAY |
| `-p`, `--project DIR` | sessions that ran in DIR or below it, even if DIR is gone |
| `-H`, `--here` | sessions that ran in this directory or below it |
| `-L`, `--latest` | take the newest match without asking |
| `-1`, `--select-1` | take the match without asking when only one session matches |
| `-l`, `--list` | print the matching sessions |
| `--json` | print them as JSON lines, with every directory and the resume command |
| `-m`, `--messages` | look in what was said too |
| `-r`, `--resume` | resume the chosen session |
| `--read` | show the chosen session's conversation |
| `--id` | print the chosen session's ID |
| `-c`, `--copy` | copy instead: the directory, or the resume command, conversation or ID |
| `-P`, `--print` | print that instead, as ayyceedee does when its output goes to a pipe or a file |
| `-n`, `--limit N` | at most N sessions |
| `--height HEIGHT` | sessions in the picker, or a percentage of the terminal (`ACD_HEIGHT`) |

An empty `ACD_*` variable counts as unset.

| Command | |
|---|---|
| `acd init SHELL` | print the shell function; without SHELL, say how to add it to the shell you're in; `--install` adds it |
| `acd completions SHELL` | print a completion script |
| `acd agents` | list the agents, where ayyceedee looks for their sessions and what it found |
| `acd config` | print a config file to start from; `--create`, `--edit` and `--path` for yours |

## Exit status

ayyceedee exits with 0 when it has done what was asked, 1 when no session matched, 2 for an error, and 130 when the picker is cancelled. After resuming a session, it exits with the agent's status.
