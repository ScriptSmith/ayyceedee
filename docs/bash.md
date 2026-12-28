# The bash version

[acd.sh](../acd.sh) does the core of ayyceedee on Linux in under 100 lines of bash, with [fzf](https://github.com/junegunn/fzf) as the picker. It lists the Claude Code and GitHub Copilot CLI sessions on this machine, newest first, and prints the scratch directory of the one you choose: Claude Code's scratchpad, or Copilot's `files` directory.

```sh
curl -fsSLO https://raw.githubusercontent.com/ScriptSmith/ayyceedee/main/acd.sh && chmod +x acd.sh
cd "$(./acd.sh)"             # pick a session, go to its scratch directory
cd "$(./acd.sh rust cli)"    # the same, with the list filtered to start with
```

A script can't change its shell's directory, so it prints the directory for `cd`. To have it as a command, put the script on your `PATH` and this function in your shell's startup file:

```sh
acd() { local dir; dir=$(acd.sh "$@") && cd "$dir"; }
```

Each line of the list has the session's agent, when it was last active, the directory it ran in, its title and its ID. Typing filters on all of them as fzf does, so `claude` keeps one agent's sessions, `2026-12-14` one day's, and a pasted ID one session.

| Key | Prints |
|---|---|
| Enter | the session's scratch directory, which the script makes if it isn't there yet, private to you |
| Ctrl-O | the directory the session ran in |
| Ctrl-R | the same, after running `claude --resume ID` or `copilot --resume=ID` there |

It needs bash 4.4 or later, fzf 0.29 or later, and GNU coreutils, grep and xargs. It follows `CLAUDE_CONFIG_DIR`, `CLAUDE_CODE_TMPDIR`, `TMPDIR` and `COPILOT_HOME`. `./acd.sh --help` lists the keys.

## How it works

A Claude Code session is a transcript, `~/.claude/projects/<project>/<id>.jsonl`, and a Copilot session is a directory, `~/.copilot/session-state/<id>/`. The script takes a session to have been last active when its transcript was written, or for Copilot the newer of its `workspace.yaml` and `events.jsonl`.

For Claude Code, one `grep` over all the transcripts finds where each session ran, and stops reading a transcript at its first `"cwd"`. Titles take one `tail` and one more `grep`. Claude Code repeats a session's title records near the end of its transcript as the session goes on, so the script reads the last megabyte of each. It takes the last title you gave the session, or else the last one Claude Code made up, a summary, or your last prompt. For Copilot, bash reads the `name`, `summary` and `cwd` lines of each `workspace.yaml`.

A Claude Code session's scratchpad is `<tmp>/claude-<uid>/s/<key>/scratchpad`, where `<key>` is the first eight bytes of the SHA-256 of the session's ID, as a number modulo 10<sup>12</sup>. Bash's arithmetic is signed and 64 bits wide, and half of those numbers would come out negative in it. So the script takes the remainder of the first 44 bits, then the remainder of that with the last 20 bits appended. It uses the older `<tmp>/claude-<uid>/<project>/<id>/scratchpad` when that directory exists and the newer one doesn't, as ayyceedee does.

For Ctrl-R, the script changes to the directory the session ran in and runs the agent with its output on the terminal. When the agent exits, the script prints the directory, so the function leaves you there.

## Compared with ayyceedee

- It knows Claude Code and Copilot. ayyceedee knows ten more agents.
- It takes longer to list sessions. On a machine with 914 Copilot sessions and 260 Claude Code sessions, whose transcripts come to 2 GB, the script builds its list in 0.7 seconds and ayyceedee in 0.03.
- It looks for a Claude Code session's title only in the last megabyte of the transcript. ayyceedee reads the whole transcript when the end has no title. A session with no title, summary or last prompt has nothing for a title in the script's list, and in ayyceedee's it has its first prompt or slash command.
- It leaves out a Copilot session with no name or summary unless the session has files. ayyceedee lists it under its first prompt. Of a name that runs over several lines, the script shows the first.
- It shows where a Claude Code session started, even after `/cd` has moved it.
- It doesn't list scratchpads whose transcripts are gone, and it doesn't check whether a transcript is a subagent's, as ayyceedee does for older versions of Claude Code.
- It has no search of what was said, no preview, and no `read`, `id`, `state` or `memory` actions. It doesn't copy anything, and doesn't mark the sessions that are open.
- It takes no options, so it has none of `--list`, `--json`, `--latest` or the filters by agent, time and project. Typing an agent, a date or a directory into fzf filters the list instead.
- Tab doesn't choose what Enter does. Ctrl-O and Ctrl-R are the other two actions.
- It doesn't read ayyceedee's config file, so it resumes sessions with the agents' plain commands.
- It runs only on Linux.
