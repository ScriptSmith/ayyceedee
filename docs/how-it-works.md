# How ayyceedee works

## Where it looks

| Agent | `-a` | Sessions | Scratch directory (`files`) | Resumed with |
|---|---|---|---|---|
| Claude Code | `claude` | `~/.claude/projects/<project>/<id>.jsonl` | `<tmp>/claude-<uid>/s/<key>/scratchpad` | `claude --resume <id>` |
| GitHub Copilot CLI | `copilot` | `~/.copilot/session-state/<id>/` | `~/.copilot/session-state/<id>/files` | `copilot --resume=<id>` |
| Gemini CLI | `gemini` | `~/.gemini/tmp/<project>/chats/` | `~/.gemini/tmp/<project>/<id>` | `gemini --resume <id>` |
| Codex CLI | `codex` | `~/.codex/sessions/`, `~/.codex/state_<n>.sqlite` | none | `codex resume <id>` |
| OpenCode | `opencode` | `~/.local/share/opencode/opencode.db` | none | `opencode --session <id>` |
| Qwen Code | `qwen` | `~/.qwen/projects/<project>/chats/` | none | `qwen --resume <id>` |
| Goose | `goose` | `~/.local/share/goose/sessions/sessions.db` | none | `goose session --resume --session-id <id>` |
| Cursor CLI | `cursor` | `~/.cursor/chats/<hash>/<id>/` | none | `cursor-agent --resume <id>` |
| Crush | `crush` | `<project>/.crush/crush.db`, listed in `~/.local/share/crush/projects.json` | none | `crush --session <id>` |
| Factory Droid | `droid` | `~/.factory/sessions/<project>/<id>.jsonl` | none | `droid --resume <id>` |
| Pi | `pi` | `~/.pi/agent/sessions/<project>/` | none | `pi --session <file>` |
| Kiro CLI | `kiro` | `~/.kiro/sessions/<hash>/<id>/` | none | `kiro-cli chat --resume-id <id>` |

`acd agents` shows where it looks on this machine, how many sessions it found and whether each agent is installed.

ayyceedee follows the environment variables that move these directories, such as `CLAUDE_CONFIG_DIR`, `CLAUDE_CODE_TMPDIR`, `CODEX_HOME`, `COPILOT_HOME`, `XDG_DATA_HOME`, `GEMINI_CLI_HOME`, `QWEN_HOME`, `GOOSE_PATH_ROOT`, `CURSOR_CONFIG_DIR`, `CURSOR_AGENT_STORE_DIR`, `CRUSH_GLOBAL_DATA`, `FACTORY_HOME_OVERRIDE`, `PI_CODING_AGENT_DIR` and `KIRO_HOME`.

It leaves out subagent sessions, sessions an agent has archived, and sessions that were closed before anything was asked.

[sources.md](sources.md) gives the source for each of these: the agent's documentation, its code at a fixed commit, or for closed-source agents the version of the package that was searched. Claude Code, Codex, Copilot and OpenCode have been checked against real sessions, and Goose against its older session files. The others follow those agents' code and shipped packages as of December 2026.

## Claude Code's scratchpads

Claude Code names a session's scratchpad directory after the first eight bytes of the SHA-256 of its session ID, read as a big-endian number, modulo 10<sup>12</sup>. Its documentation doesn't say so; this was worked out from sessions and checked against them. Older versions used `<project>/<id>/scratchpad`, and ayyceedee uses that one when it exists.

`<tmp>` is `$CLAUDE_CODE_TMPDIR`, or else `/tmp` on macOS and the system's temporary directory elsewhere (`$TMPDIR` on Linux, `%TEMP%` on Windows).

Claude Code keeps scratchpads only for sessions signed in to claude.ai or the Anthropic API. Scratchpads with files in them whose transcripts are gone appear as "(no transcript)".

## Memory directories

| Agent | For the project | For all projects |
|---|---|---|
| Claude Code | `~/.claude/projects/<project>/memory` | none |
| Gemini CLI | `~/.gemini/tmp/<project>/memory` | none |
| Qwen Code | `~/.qwen/projects/<project>-<hash>/memory` | `~/.qwen/memories` |
| Goose | `.goose/memory` where the session ran | `~/.config/goose/memory` |
| Codex CLI | none | `~/.codex/memories` or `~/.codex/memories_v2` |
| OpenCode | none | `~/.local/share/opencode/files/memory`, with its `home_memory` flag on |
| Kiro CLI | none | `~/.kiro/memories`, or `~/.kiro/identities/<user>/memories` with memory sync on |
| Cursor CLI | none | `~/.local/state/cursor/agent-stores/cursor_agent_stores/<user>/files/memory` |

ayyceedee takes the project's directory if there is a file in it, and otherwise the one for all projects. Agents make these directories before they have anything to remember, so an empty one, or one with only hidden files, counts as none. Cursor can also keep memory for a single chat, beside the user's in a directory named after the chat, and ayyceedee takes that first.

Copilot's memories are in your GitHub account and Crush's are in its sessions' database, so there is no directory to go to. ayyceedee found no memory of their own for Droid or Pi.

Claude Code names its transcripts' directory after the directory a session ran in, but its memory's after the git repository, so worktrees and subdirectories share one. ayyceedee reads `.git` to find the repository, and looks beside the transcript when there is no memory there. If you have moved memory with the `autoMemoryDirectory` setting, it follows that in your settings and the project's, but not in managed settings or ones given with `--settings`.

Memory can outlast the sessions it came from. ayyceedee lists sessions, so it can't take you to a project's memory once the last of its transcripts is gone.

## Which sessions are open

Each Claude Code process keeps a file named after its process ID in `~/.claude/sessions/`, with the ID of its session and whether it is busy or idle. ayyceedee marks those sessions ● working or ○ waiting for you, if the process is still running. On Linux it also checks that the process started when the file says, so that a later process given the same ID doesn't count.

While Copilot has a session open, it keeps an `inuse.<pid>.lock` file in the session's directory. ayyceedee marks the session ◎ open if that process is running. Copilot doesn't say there whether it is working.

The other agents leave nothing that says a session is open, so their sessions get no mark. ayyceedee can't tell which processes are running on Windows, so it marks none there.

## What it reads and writes

ayyceedee opens the agents' files and databases read-only. It writes only:

- the scratch directory it makes when you choose one that doesn't exist yet, private to you
- the cache of message text
- the clipboard, when you ask it to copy
- your shell's startup file, and for nushell `acd.nu` beside config.nu, when you run `acd init --install`

For titles and for what was said, ayyceedee reads the same records the agents write. It takes your prompts and the agents' replies, and leaves out tool calls, tool output, reasoning, system and hook messages, and subagents' messages.

## The message cache

Searching what was said reads every transcript the first time. ayyceedee keeps the text it found, with each transcript's size and modification time, in one file:

- `~/.cache/ayyceedee/messages`, or `$XDG_CACHE_HOME/ayyceedee/messages`, on Linux
- `~/Library/Caches/ayyceedee/messages` on macOS
- `%LOCALAPPDATA%\ayyceedee\messages` on Windows

The next search reads only the transcripts whose size or time has changed, and drops those that are gone. The directory is readable only by you, and so is the file, since it holds a copy of what was said. ayyceedee writes a new file and renames it over the old one, so two searches at once can't leave it half written. Sessions kept in databases (OpenCode, Goose and Crush) are read from the database each time.

`cache = false` in the config file turns the cache off.

## The shell function

The function makes a temporary file and runs the `acd` program with `ACD_CD_FILE` naming it. When you choose a directory, the program writes it to the file, and the function changes to it once the program exits. ayyceedee keeps `ACD_CD_FILE` from the programs it runs, such as an agent it resumes or your pager.

When the function's output is captured or redirected, it runs the program without the variable, so the program prints the directory instead.

When stdout is not a terminal, the picker draws on `/dev/tty`, so `dir=$(acd)` shows the picker and captures only the directory.

## Resuming

ayyceedee runs the agent with the session's working directory as its own, and waits for it. While it waits, Ctrl-C and Ctrl-\ go to the agent: ayyceedee catches them and carries on waiting, as a shell does, and the agent starts with the usual handling. When the agent exits, ayyceedee passes on its exit status, or 128 plus the signal that ended it, and the shell function goes to that directory.

## Icons

To guess whether the terminal has a Nerd Font, ayyceedee passes its environment to the [has-nerd-font](https://github.com/sargunv/has-nerd-font) library, which may read the settings of Alacritty, iTerm2, Terminal.app, VS Code or Zed to find the font. Inside tmux, the environment names tmux and not the terminal, so ayyceedee first asks tmux, with `tmux display-message`, which terminal its client is in, and passes that on. When has-nerd-font can't tell and `VTE_VERSION` is set, as terminals built on VTE set it, or tmux says its client's terminal is VTE, ayyceedee runs `fc-list` to ask fontconfig whether an installed font has every agent's icon. This happens once, when the picker starts, and only with `icons = "auto"`.
