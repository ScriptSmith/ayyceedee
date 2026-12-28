<p align="center"><img src="docs/logo.svg" alt="A magnifying glass finding one folder among several sleeping ones" width="160"></p>

# ayyceedee: cd into agent sessions

The `acd` command lists every coding agent session on this machine and lets you change to its scratch or artifact directory. For each session you can also change to the directory it ran in, resume it in its agent, read its conversation, or copy its ID.

It knows Claude Code, Codex CLI, GitHub Copilot CLI, OpenCode, Gemini CLI, Qwen Code, Goose, Cursor CLI, Crush, Factory Droid, Pi and Kiro CLI.

![acd lists sessions from several agents, filters them to a Claude Code session and previews its conversation, goes to its scratchpad and looks at the files there, then searches what was said for "webhook" and resumes the Claude Code session it finds, in the directory that session ran in](docs/demo.svg)

```sh
acd                          # pick a session, go to its scratch directory
acd rust cli                 # the same, with the list filtered to start with
acd -m webhook               # find sessions by what was said in them
acd -L                       # go to the newest session's, without asking
acd -r -L -H                 # resume the newest session that ran in this directory
acd -a claude,copilot -s 2d  # only Claude Code and Copilot sessions from the last two days
acd --on yesterday -t cwd    # go to where one of yesterday's sessions ran
acd -L -H -t memory          # go to what an agent remembers about this project
acd --read                   # pick a session and read its conversation
acd --id -c -L -a codex      # copy the ID of the newest Codex session
acd -l -s monday             # list this week's sessions
acd -l | cut -f2             # the IDs of all the sessions
acd agents                   # where ayyceedee looks, and what it found
```

## Use cases

- Get to the files an agent wrote in its scratchpad or artifact directory, without digging through `/tmp` or `~/.copilot` for the right session ID.
- Pick up a session where you left it, in whichever agent it was, in the directory it ran in.
- Find a session by something you or the agent said in it, when its title doesn't help.
- Read, edit or delete what an agent remembers about a project.
- Hand a session's ID, resume command or conversation to another tool or agent.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/ScriptSmith/ayyceedee/main/install.sh | sh
```

To run it from npm or PyPI without installing it:

```sh
npx ayyceedee
```

```sh
uvx ayyceedee
```

To install it from there, or from crates.io:

```sh
npm install -g ayyceedee
```

```sh
uv tool install ayyceedee
```

```sh
pipx install ayyceedee
```

```sh
cargo install ayyceedee
```

Each package installs the `acd` command, and the npm and PyPI packages also install it as `ayyceedee` ([details](docs/install.md)).

You can also download ayyceedee from the [latest release](https://github.com/ScriptSmith/ayyceedee/releases/latest).

Then add the `acd` function to your shell. A program can't change its shell's directory, so `acd` in your shell is a function that runs the program and goes where it says. The install script offers to add it to the startup file of the shell you run the script from. If you said no or installed another way, run:

```sh
acd init --install
```

That adds a line to the startup file of the shell you run it in. To add the line yourself, `acd init` prints it for that shell:

```sh
eval "$(acd init zsh)"                                        # ~/.zshrc
eval "$(acd init bash)"                                       # ~/.bashrc
acd init fish | source                                        # ~/.config/fish/config.fish
acd init nushell | save -f ~/.config/nushell/acd.nu           # then `source acd.nu` in config.nu
acd init powershell | Out-String | Invoke-Expression          # $PROFILE
eval "$(acd init posix)"                                      # dash, ksh and other POSIX shells
```

Without the function, ayyceedee prints the directory instead, so `cd "$(acd)"` works too. [docs/usage.md](docs/usage.md#setup) covers completions and naming the function something else.

Too big or complicated for your liking? Get the core of it for Claude Code and Copilot with a 100 line [bash script](docs/bash.md) and fzf.

## Getting started

Run `acd`. It lists sessions newest first; type to filter them, as in fzf. Enter takes you to the session's scratch or artifact directory, or for agents that keep none, the directory it ran in. ● marks a session its agent is working on now, and ○ one that is waiting for you.

The line at the bottom shows what Enter will do. Tab and Shift-Tab change it:

- `files`: the session's scratch or artifact directory
- `state`: where the agent keeps the session's transcript and other records
- `cwd`: the directory the session ran in
- `memory`: where the agent keeps what it remembers between sessions, for agents that do
- `resume`: run the agent on the session, in the directory it ran in, and stay there afterwards
- `read`: show the conversation in your pager
- `id`: print the session's ID

Ctrl-R resumes the selected session, Ctrl-Y copies what Enter would give (the directory, the resume command, the conversation or the ID), Ctrl-/ shows the conversation beside the list, and Ctrl-S also searches what was said in each session.

## In scripts

`acd` works as a plain command too. When its output goes to a pipe or a file, it prints what Enter would give rather than doing it: the directory, the command that resumes the session, the conversation or the ID. `--print` does the same on a terminal. Through a pipe, `--list` prints one session to a line with tab-separated fields, and `--json` prints every field as JSON lines.

```sh
cd "$(acd -L -H)"                             # the newest session's scratch directory, here
acd -l -a codex -s 1w | cut -f2               # the IDs of this week's Codex sessions
acd --read -L | grep -i error                 # what the newest session said about errors
acd --json -m webhook | jq -r .dir            # the directories of sessions that mention webhooks
```

`acd -h` is a short summary, and `acd --help` lists every option, key and example.

## Settings

ayyceedee reads `~/.config/ayyceedee/config.toml` (`%APPDATA%\ayyceedee\config.toml` on Windows) if there is one. It can set what Enter does at first, which agents to list, how many sessions the picker shows, whether the preview starts out shown, whether the picker takes the mouse, icons for agents, the marks for open sessions, message search and its cache, and the commands that resume sessions, such as `claude --resume {id} --permission-mode plan`.

```sh
acd config --edit      # open it in your editor, creating it with every setting commented out
```

## Documentation

- [docs/usage.md](docs/usage.md): setup, the picker and its keys, actions and copying, matching, searching what was said, times, settings, every option and exit status.
- [docs/how-it-works.md](docs/how-it-works.md): where each agent keeps its sessions, what ayyceedee reads and writes, the message cache, and the shell function.
- [docs/sources.md](docs/sources.md): for each agent, the documentation or code that shows where it keeps its sessions and how it resumes them.
- [docs/bash.md](docs/bash.md): acd.sh, the core of ayyceedee in a bash script, how it works, and what it leaves out.

## License

ayyceedee is MIT or Apache-2.0, at your option.
