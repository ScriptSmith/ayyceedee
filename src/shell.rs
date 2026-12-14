//! The shell functions that `acd init` prints. A program can't change its shell's directory,
//! so the function runs acd with $ACD_CD_FILE naming a file, and changes to the directory acd
//! writes there. Everything else acd prints, such as --list, goes to the terminal as usual.

use std::path::PathBuf;

use clap::ValueEnum;

use crate::util;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Shell {
    Bash,
    Zsh,
    Fish,
    #[value(alias = "nu")]
    Nushell,
    #[value(alias = "pwsh")]
    Powershell,
    /// Any POSIX shell, such as dash or ksh
    #[value(alias = "sh")]
    Posix,
}

pub fn init(shell: Shell, name: &str) -> Result<String, String> {
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c)) || name.starts_with('-')
    {
        return Err(format!("--cmd {name:?}: use letters, digits, - and _"));
    }
    let template = match shell {
        Shell::Bash | Shell::Zsh => BASH_ZSH,
        Shell::Posix => POSIX,
        Shell::Fish => FISH,
        Shell::Nushell => NUSHELL,
        Shell::Powershell => POWERSHELL,
    };
    Ok(template.replace("__NAME__", name))
}

/// The lines to add for each shell, and where.
pub const SETUP: &str = r#"Add it to your shell's startup file:
  bash        eval "$(acd init bash)"         in ~/.bashrc
  zsh         eval "$(acd init zsh)"          in ~/.zshrc
  fish        acd init fish | source          in ~/.config/fish/config.fish
  nushell     acd init nushell | save -f ~/.config/nushell/acd.nu, then source it in config.nu
  powershell  acd init powershell | Out-String | Invoke-Expression    in $PROFILE
  posix       eval "$(acd init posix)"        for dash, ksh and other POSIX shells"#;

/// How to set up the function in the shell acd was run from, or in each shell if that can't
/// be told.
pub fn setup(name: &str) -> String {
    let set = std::env::var_os(crate::CD_FILE).is_some();
    let already = if set { "This shell has the function already.\n\n" } else { "" };
    let Some(shell) = current() else { return format!("{already}{SETUP}\n") };
    let cmd = if name == "acd" { String::new() } else { format!(" --cmd {name}") };
    let config = |var: &str, rest: &str| {
        std::env::var_os(var).map_or_else(|| util::home().join(".config"), PathBuf::from).join(rest)
    };
    let (file, line) = match shell {
        Shell::Bash => ("~/.bashrc".to_string(), format!("eval \"$(acd init bash{cmd})\"")),
        Shell::Zsh => {
            let dir = std::env::var_os("ZDOTDIR").map_or_else(util::home, PathBuf::from);
            (util::tilde(&dir.join(".zshrc")), format!("eval \"$(acd init zsh{cmd})\""))
        }
        Shell::Fish => {
            (util::tilde(&config("XDG_CONFIG_HOME", "fish/config.fish")), format!("acd init fish{cmd} | source"))
        }
        Shell::Nushell => {
            let saved = util::tilde(&config("XDG_CONFIG_HOME", "nushell/acd.nu"));
            return format!(
                "{already}Save the function where nushell keeps its settings:\n\n  acd init nushell{cmd} | save -f {saved}\n\n\
                 then add this line to config.nu, which `config nu` opens, and open a new shell:\n\n  source acd.nu\n"
            );
        }
        Shell::Powershell => (
            "your profile, the file $PROFILE names".to_string(),
            format!("acd init powershell{cmd} | Out-String | Invoke-Expression"),
        ),
        Shell::Posix => {
            let file = std::env::var_os("ENV").map_or_else(
                || "the file your shell reads at startup, such as ~/.kshrc".to_string(),
                |env| util::tilde(&PathBuf::from(env)),
            );
            (file, format!("eval \"$(acd init posix{cmd})\""))
        }
    };
    format!(
        "{already}Add this line to {file}, then open a new shell:\n\n  {line}\n\n\
         acd init --help shows the other shells.\n"
    )
}

/// The shell acd was run from: its parent process if that is a shell, else the login shell.
pub fn current() -> Option<Shell> {
    parent_name()
        .as_deref()
        .and_then(by_name)
        .or_else(|| std::env::var_os("NU_VERSION").map(|_| Shell::Nushell))
        .or_else(|| by_name(&std::env::var("SHELL").ok()?))
}

/// The shell a program name or path is, as in "zsh", "-zsh" for a login shell, or "/bin/zsh".
fn by_name(name: &str) -> Option<Shell> {
    let base = name.trim().rsplit(['/', '\\']).next()?.trim_start_matches('-');
    let base = base.strip_suffix(".exe").unwrap_or(base);
    Some(match base {
        "bash" => Shell::Bash,
        "zsh" => Shell::Zsh,
        "fish" => Shell::Fish,
        "nu" => Shell::Nushell,
        "pwsh" | "powershell" => Shell::Powershell,
        "sh" | "dash" | "ash" | "ksh" | "mksh" | "oksh" | "loksh" | "yash" | "posh" => Shell::Posix,
        _ => return None,
    })
}

#[cfg(target_os = "linux")]
fn parent_name() -> Option<String> {
    std::fs::read_to_string(format!("/proc/{}/comm", std::os::unix::process::parent_id())).ok()
}

#[cfg(all(unix, not(target_os = "linux")))]
fn parent_name() -> Option<String> {
    let out = std::process::Command::new("ps")
        .args(["-o", "comm=", "-p", &std::os::unix::process::parent_id().to_string()])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    String::from_utf8(out.stdout).ok()
}

#[cfg(not(unix))]
fn parent_name() -> Option<String> {
    None
}

const BASH_ZSH: &str = r#"__NAME__() {
  # When its output is captured, as in dir=$(__NAME__), acd prints the directory instead.
  if [ ! -t 1 ]; then
    \command acd "$@"
    return
  fi
  local __acd_file __acd_dir __acd_status
  __acd_file=$(mktemp "${TMPDIR:-/tmp}/acd.XXXXXX") || return
  ACD_CD_FILE=$__acd_file \command acd "$@"
  __acd_status=$?
  if [ -s "$__acd_file" ]; then
    __acd_dir=$(\command cat -- "$__acd_file")
    builtin cd -- "$__acd_dir" || __acd_status=$?
  fi
  \command rm -f -- "$__acd_file"
  return "$__acd_status"
}
"#;

const POSIX: &str = r#"__NAME__() {
  if [ ! -t 1 ]; then
    \command acd "$@"
    return
  fi
  __acd_file=$(mktemp "${TMPDIR:-/tmp}/acd.XXXXXX") || return
  ACD_CD_FILE=$__acd_file \command acd "$@"
  __acd_status=$?
  if [ -s "$__acd_file" ]; then
    __acd_dir=$(\command cat -- "$__acd_file")
    cd -- "$__acd_dir" || __acd_status=$?
  fi
  \command rm -f -- "$__acd_file"
  unset __acd_file __acd_dir
  return "$__acd_status"
}
"#;

const FISH: &str = r#"function __NAME__ --description 'go to a coding agent session'
    if not isatty stdout
        command acd $argv
        return $status
    end
    set -l tmp /tmp
    set -q TMPDIR[1]; and set tmp $TMPDIR
    set -l file (mktemp $tmp/acd.XXXXXX); or return
    ACD_CD_FILE=$file command acd $argv
    set -l code $status
    if test -s $file
        set -l dir (string collect < $file)
        cd -- $dir; or set code $status
    end
    command rm -f -- $file
    return $code
end
"#;

const NUSHELL: &str = r#"def --env --wrapped __NAME__ [...args: string] {
    let file = (mktemp --tmpdir acd.XXXXXX)
    let code = try { with-env { ACD_CD_FILE: $file } { ^acd ...$args }; 0 } catch {|e| $e.exit_code? | default 1 }
    let dir = (open --raw $file | decode utf-8)
    rm -f $file
    if ($dir | is-not-empty) { cd $dir }
    if $code != 0 { error make --unspanned { msg: $"acd exited with status ($code)" } }
}
"#;

const POWERSHELL: &str = r#"function __NAME__ {
    $file = [System.IO.Path]::GetTempFileName()
    $code = 0
    try {
        $exe = Get-Command -Name acd -CommandType Application -ErrorAction Stop | Select-Object -First 1
        $env:ACD_CD_FILE = $file
        & $exe @args
        $code = $LASTEXITCODE
        $dir = [System.IO.File]::ReadAllText($file)
        if ($dir) { Set-Location -LiteralPath $dir }
    } finally {
        Remove-Item Env:ACD_CD_FILE -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $file -Force -ErrorAction SilentlyContinue
    }
    $global:LASTEXITCODE = $code
}
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(init(Shell::Zsh, "acd").unwrap().starts_with("acd() {"));
        assert!(init(Shell::Fish, "ad").unwrap().starts_with("function ad "));
        assert!(init(Shell::Bash, "").is_err());
        assert!(init(Shell::Bash, "a;rm").is_err());
        assert!(init(Shell::Bash, "-x").is_err());
    }

    #[test]
    fn knows_shells() {
        assert_eq!(by_name("zsh\n"), Some(Shell::Zsh));
        assert_eq!(by_name("-zsh"), Some(Shell::Zsh));
        assert_eq!(by_name("/usr/local/bin/fish"), Some(Shell::Fish));
        assert_eq!(by_name("C:\\Program Files\\PowerShell\\7\\pwsh.exe"), Some(Shell::Powershell));
        assert_eq!(by_name("dash"), Some(Shell::Posix));
        assert_eq!(by_name("tmux: server"), None);
        assert_eq!(by_name(""), None);
    }
}
