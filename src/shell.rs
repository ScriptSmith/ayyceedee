//! The shell functions that `acd init` prints. A program can't change its shell's directory,
//! so the function runs acd with $ACD_CD_FILE naming a file, and changes to the directory acd
//! writes there. Everything else acd prints, such as --list, goes to the terminal as usual.

use std::io::Write;
use std::path::{Path, PathBuf};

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
  posix       eval "$(acd init posix)"        for dash, ksh and other POSIX shells
acd init --install adds it to the startup file of the shell you're in, and
acd init SHELL --install to that shell's."#;

/// How to set up the function in the shell acd was run from, or in each shell if that can't
/// be told.
pub fn setup(name: &str) -> String {
    let set = std::env::var_os(crate::CD_FILE).is_some();
    let already = if set { "This shell has the function already.\n\n" } else { "" };
    let Some(shell) = current() else { return format!("{already}{SETUP}\n") };
    let cmd = cmd_option(name);
    let install = format!("acd init --install{cmd} adds it for you, and acd init --help shows the other shells.");
    if shell == Shell::Nushell {
        return format!(
            "{already}Save the function where nushell keeps its settings:\n\n  \
             acd init nushell{cmd} | save -f {}\n\n\
             then add this line to config.nu, which `config nu` opens, and open a new shell:\n\n  source acd.nu\n\n{install}\n",
            util::tilde(&nushell_dir().join("acd.nu")),
        );
    }
    let (line, file) = startup(shell, name);
    let file = file.map_or_else(
        || match shell {
            Shell::Powershell => "your profile, the file $PROFILE names".to_string(),
            _ => "the file your shell reads at startup, such as ~/.kshrc".to_string(),
        },
        |f| util::tilde(&f),
    );
    format!("{already}Add this line to {file}, then open a new shell:\n\n  {line}\n\n{install}\n")
}

/// Adds the line that sets up the function to the startup file of `shell`, unless the file runs
/// acd init already, and says what it did. For nushell, it also saves the function as acd.nu
/// beside config.nu, which the line sources.
pub fn install(shell: Shell, name: &str) -> Result<String, String> {
    let function = init(shell, name)?;
    let (line, file) = startup(shell, name);
    let Some(file) = file else {
        return Err(match shell {
            Shell::Powershell => format!(
                "could not ask pwsh or powershell where your profile is; add this line to the file $PROFILE names:\n  {line}"
            ),
            _ => format!(
                "$ENV is not set, so ayyceedee can't tell which file your shell reads at startup; add this line to it:\n  {line}"
            ),
        });
    };
    let shown = util::tilde(&file);
    let mut saved = String::new();
    if shell == Shell::Nushell {
        let path = file.with_file_name("acd.nu");
        create_parent(&path)?;
        std::fs::write(&path, function).map_err(|e| format!("could not write {}: {e}", util::tilde(&path)))?;
        saved = format!("Saved the function to {}.\n", util::tilde(&path));
    }
    let needle = if shell == Shell::Nushell { "acd.nu" } else { "acd init" };
    Ok(match add_line(&file, &line, needle)? {
        Added::Now => format!("{saved}Added this line to {shown}:\n\n  {line}\n\nOpen a new shell to use it.\n"),
        Added::Already => format!("{saved}{shown} sets up the function already.\n"),
        Added::Other(found) => format!(
            "{saved}{shown} sets up the function already, with this line, so ayyceedee left it as it is:\n\n  {found}\n"
        ),
    })
}

#[derive(Debug, PartialEq)]
enum Added {
    Now,
    Already,
    /// The file has a different line that mentions the needle.
    Other(String),
}

/// Appends `line` to `file`, unless a line in it that isn't a comment is `line` or mentions
/// `needle`. Appending, rather than writing a new file, keeps a link, as from a dotfiles
/// repository, pointing where it did.
fn add_line(file: &Path, line: &str, needle: &str) -> Result<Added, String> {
    let shown = util::tilde(file);
    let text = match std::fs::read(file) {
        Ok(bytes) => String::from_utf8(bytes)
            .map_err(|_| format!("{shown} is not UTF-8, so ayyceedee left it alone; add this line to it:\n  {line}"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("could not read {shown}: {e}")),
    };
    let lines = text.lines().map(str::trim).filter(|l| !l.starts_with('#'));
    if let Some(found) = lines.filter(|l| l.contains(needle)).min_by_key(|l| *l != line) {
        return Ok(if found == line { Added::Already } else { Added::Other(found.to_string()) });
    }
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut add = String::new();
    if !text.trim().is_empty() {
        if !text.ends_with('\n') {
            add.push_str(nl);
        }
        if !text.ends_with("\n\n") && !text.ends_with("\n\r\n") {
            add.push_str(nl);
        }
    }
    add.push_str(line);
    add.push_str(nl);
    create_parent(file)?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .map_err(|e| format!("could not open {shown}: {e}"))?;
    f.write_all(add.as_bytes()).map_err(|e| format!("could not write {shown}: {e}"))?;
    Ok(Added::Now)
}

fn create_parent(file: &Path) -> Result<(), String> {
    match file.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => {
            std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", util::tilde(dir)))
        }
        _ => Ok(()),
    }
}

fn cmd_option(name: &str) -> String {
    if name == "acd" { String::new() } else { format!(" --cmd {name}") }
}

/// The line that sets up the function in `shell`, and the startup file it goes in, if acd can
/// tell. For nushell, the line sources acd.nu, and the file is config.nu.
fn startup(shell: Shell, name: &str) -> (String, Option<PathBuf>) {
    let cmd = cmd_option(name);
    match shell {
        Shell::Bash => (format!("eval \"$(acd init bash{cmd})\""), Some(util::home().join(".bashrc"))),
        Shell::Zsh => (
            format!("eval \"$(acd init zsh{cmd})\""),
            Some(util::env_dir("ZDOTDIR").unwrap_or_else(util::home).join(".zshrc")),
        ),
        Shell::Fish => (format!("acd init fish{cmd} | source"), Some(xdg_config().join("fish").join("config.fish"))),
        Shell::Nushell => ("source acd.nu".into(), Some(nushell_dir().join("config.nu"))),
        Shell::Powershell => {
            (format!("acd init powershell{cmd} | Out-String | Invoke-Expression"), powershell_profile())
        }
        Shell::Posix => (format!("eval \"$(acd init posix{cmd})\""), util::env_dir("ENV")),
    }
}

fn xdg_config() -> PathBuf {
    util::env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| util::home().join(".config"))
}

/// Where nushell keeps config.nu, as nu says, or else where it keeps it by default.
fn nushell_dir() -> PathBuf {
    if let Some(dir) = ask("nu", &["-n", "-c", "print $nu.default-config-dir"]) {
        return dir;
    }
    let base = if util::env_dir("XDG_CONFIG_HOME").is_some() {
        None
    } else if cfg!(target_os = "macos") {
        Some(util::home().join("Library/Application Support"))
    } else if cfg!(windows) {
        util::env_dir("APPDATA")
    } else {
        None
    };
    base.unwrap_or_else(xdg_config).join("nushell")
}

/// The profile PowerShell runs at startup, $PROFILE, as PowerShell 7 says, or Windows
/// PowerShell without it.
fn powershell_profile() -> Option<PathBuf> {
    let args = ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", "$PROFILE"];
    ask("pwsh", &args).or_else(|| if cfg!(windows) { ask("powershell", &args) } else { None })
}

/// A path that a program prints.
fn ask(program: &str, args: &[&str]) -> Option<PathBuf> {
    let out = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    let path = text.trim();
    (out.status.success() && !path.is_empty()).then(|| PathBuf::from(path))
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
    fn adds_a_line_once() {
        let dir = std::env::temp_dir().join(format!("acd-test-{}", std::process::id()));
        let file = dir.join("sub").join("rc");
        let line = "eval \"$(acd init zsh)\"";
        assert_eq!(add_line(&file, line, "acd init"), Ok(Added::Now));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("{line}\n"));
        assert_eq!(add_line(&file, line, "acd init"), Ok(Added::Already));

        std::fs::write(&file, "export A=1").unwrap();
        assert_eq!(add_line(&file, line, "acd init"), Ok(Added::Now));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("export A=1\n\n{line}\n"));

        std::fs::write(&file, "a\r\n\r\n").unwrap();
        assert_eq!(add_line(&file, line, "acd init"), Ok(Added::Now));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("a\r\n\r\n{line}\r\n"));

        std::fs::write(&file, "# eval \"$(acd init zsh)\"\n  eval \"$(acd init zsh --cmd ad)\"\n").unwrap();
        let other = Added::Other("eval \"$(acd init zsh --cmd ad)\"".into());
        assert_eq!(add_line(&file, line, "acd init"), Ok(other));
        std::fs::remove_dir_all(&dir).unwrap();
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
