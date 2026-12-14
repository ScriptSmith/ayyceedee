#!/usr/bin/env bash
# Usage: acd.sh [QUERY]...
#
# The core of ayyceedee (https://github.com/ScriptSmith/ayyceedee) in bash. Lists the Claude
# Code and GitHub Copilot CLI sessions on this machine in fzf, newest first and filtered by
# QUERY to start with, and prints a directory for the session you choose:
#
#   enter    its scratch directory: Claude Code's scratchpad, or Copilot's files
#   ctrl-o   the directory it ran in
#   ctrl-r   the same, after resuming the session there in its agent
#
# A script can't change its shell's directory, so run it as cd "$(acd.sh)", or put this
# function in your shell's startup file: acd() { local dir; dir=$(acd.sh "$@") && cd "$dir"; }
set -euo pipefail
shopt -s nullglob
usage() { sed -n '2,/^set/{/^set/d; s/^# \{0,1\}//; p}' "$0"; }
die() { echo "acd.sh: $*" >&2; exit 1; }
case ${1-} in -h | --help) usage; exit ;; -*) usage >&2; exit 2 ;; esac
command -v fzf >/dev/null || die "fzf is not installed"

claude=${CLAUDE_CONFIG_DIR:-$HOME/.claude}/projects
copilot=${COPILOT_HOME:-$HOME/.copilot}/session-state
tmp=$(realpath -m "${CLAUDE_CODE_TMPDIR:-${TMPDIR:-${TMP:-${TEMP:-/tmp}}}}/claude-$UID")
# shellcheck disable=SC2034  # each reads these two by name
transcripts=("$claude"/*/*.jsonl) records=("$copilot"/*/workspace.yaml "$copilot"/*/events.jsonl)
declare -A when=() cwd=() title=() best=() rank=([customTitle]=4 [aiTitle]=3 [summary]=2 [lastPrompt]=1)

# Runs a command on the files in an array, however many there are.
each() { local -n list=$1; ((${#list[@]} == 0)) || printf '%s\0' "${list[@]}" | xargs -0 "${@:2}"; }

# A session's key is its transcript without the .jsonl for Claude Code, and its directory for
# Copilot. It was last active when the newest of its files was written.
while read -r t f; do
  k=${f%.jsonl} && [[ $f != "$copilot"/* ]] || k=${f%/*}
  [[ ${k##*/} =~ ^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$ ]] || continue
  ((t <= ${when[$k]:-0})) || when[$k]=$t
done < <(each transcripts stat -c '%Y %n'; each records stat -c '%Y %n')
((${#when[@]})) || die "no Claude Code or Copilot sessions found"

# A Claude Code transcript says where the session ran in its first records.
while IFS= read -r -d '' f && IFS= read -r v; do
  v=${v#*:\"} && : "${cwd[${f%.jsonl}]:=${v%\"}}"
done < <(each transcripts grep -a -m1 -o -H --null '"cwd":"[^"]*"')

# It repeats the session's titles near its end as the session goes on. A title you gave
# comes before one Claude Code made up, then a summary, then your last prompt.
while IFS= read -r line; do
  [[ $line != '==> '* ]] || { k=${line:4:-10} && continue; }
  [[ $line =~ \"(customTitle|aiTitle|summary|lastPrompt)\":\"(([^\"\\]|\\.)+) ]] || continue
  r=${rank[${BASH_REMATCH[1]}]}
  ((r < ${best[$k]:-0})) || best[$k]=$r title[$k]=${BASH_REMATCH[2]}
done < <(each transcripts tail -v -c 1048576 |
  grep -a -E '^(==> .* <==$|\{"type":"(custom-title|ai-title|summary|last-prompt)")')

# Copilot keeps a session's name, or else a summary of it, and where it ran in workspace.yaml.
for k in "${!when[@]}"; do
  [[ -r $k/workspace.yaml ]] || continue
  while IFS= read -r line; do
    v=${line#*: }
    [[ $v != [\|\>]* ]] || { IFS= read -r v && v=${v#"${v%%[! ]*}"}; }
    [[ $v != \'*\' && $v != \"*\" ]] || { v=${v:1:-1} && v=${v//\'\'/\'}; }
    case $line in cwd:*) cwd[$k]=$v ;; name:*) title[$k]=$v ;; summary:*) : "${title[$k]:=$v}" ;; esac
  done <"$k/workspace.yaml"
done

choice=$(for k in "${!when[@]}"; do
  agent=claude t=${title[$k]-} d=${cwd[$k]-}
  if [[ $k == "$copilot"/* ]]; then
    # Sessions that were closed before anything was asked have no title and no files.
    agent=copilot files=("$k"/files/*) && [[ $t || ${#files[@]} -gt 0 ]] || continue
  else
    t=${t//\\\"/\"} && printf -v t %b "$t"
  fi
  printf '%s\t%s\t%-7s  %(%F %H:%M)T  %-24s  %s  \e[2m%s\e[0m\n' "${when[$k]}" "$k" "$agent" \
    "${when[$k]}" "${d/#"$HOME/"/"~/"}" "${t//[[:space:]]/ }" "${k##*/}"
done | sort -rn | cut -f2- | fzf --ansi --no-multi --no-print-query --tiebreak=index --delimiter=$'\t' \
  --with-nth=2.. --height=80% --layout=reverse --query="$*" --prompt='acd> ' --expect=ctrl-o,ctrl-r \
  --header='enter: scratch directory   ctrl-o: where it ran   ctrl-r: resume there') || exit

{ read -r key && IFS=$'\t' read -r k _; } <<<"$choice" && id=${k##*/}
if [[ $key ]]; then
  dir=${cwd[$k]-} && [[ $dir ]] || die "session $id doesn't say where it ran"
  if [[ $key == ctrl-r ]]; then
    cd "$dir"
    if [[ $k == "$copilot"/* ]]; then copilot --resume="$id"; else claude --resume "$id"; fi >/dev/tty || :
  fi
elif [[ $k == "$copilot"/* ]]; then
  dir=$k/files
else
  # Claude Code names a scratchpad after the first eight bytes of the SHA-256 of its session's
  # ID, as a number modulo 10^12. Older versions named it after the project and the ID.
  hash=$(printf %s "$id" | sha256sum)
  printf -v dir %s/s/%012d/scratchpad "$tmp" $(((16#${hash:0:11} % 10 ** 12 * 16 ** 5 + 16#${hash:11:5}) % 10 ** 12))
  old=$tmp/${k#"$claude/"}/scratchpad
  [[ -d $dir || ! -d $old ]] || dir=$old
fi
[[ $key ]] || (umask 077 && mkdir -p "$dir")
echo "$dir"
