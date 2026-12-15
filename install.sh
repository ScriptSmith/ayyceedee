#!/bin/sh
# Installs ayyceedee on Linux or macOS from its GitHub releases:
#   curl -fsSL https://raw.githubusercontent.com/ScriptSmith/ayyceedee/main/install.sh | sh
#
# ACD_VERSION picks a release (default: the latest), and ACD_PREFIX picks where it goes
# (default: ~/.local, so acd lands in ~/.local/bin). It then offers to add the acd shell function
# to the startup file of the shell you run it from, with acd init --install. Without a terminal to
# ask on, it adds it, and with ACD_NO_INIT=1, it doesn't.

set -eu

main() {
	repo=ScriptSmith/ayyceedee
	prefix=${ACD_PREFIX:-$HOME/.local}
	bin=$prefix/bin

	case $(uname -s) in
	Linux) os=linux ;;
	Darwin) os=macos ;;
	*) die "this script installs ayyceedee on Linux and macOS; on Windows, take the zip from the releases page" ;;
	esac
	case $(uname -m) in
	x86_64 | amd64) arch=x86_64 ;;
	aarch64 | arm64) arch=aarch64 ;;
	armv7l | armv7 | armv8l) arch=armv7 ;;
	*) die "there is no ayyceedee build for $(uname -m)" ;;
	esac
	# A shell running under Rosetta reports x86_64 on Apple silicon.
	if [ "$os" = macos ] && [ "$arch" = x86_64 ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ]; then
		arch=aarch64
	fi

	case ${ACD_VERSION:-latest} in
	latest) base=https://github.com/$repo/releases/latest/download ;;
	v*) base=https://github.com/$repo/releases/download/$ACD_VERSION ;;
	*) base=https://github.com/$repo/releases/download/v$ACD_VERSION ;;
	esac

	if command -v curl >/dev/null 2>&1; then
		fetch() { curl -fsSL --retry 2 -o "$2" "$1"; }
	elif command -v wget >/dev/null 2>&1; then
		fetch() { wget -qO "$2" "$1"; }
	else
		die "curl or wget is needed to download ayyceedee"
	fi
	if command -v sha256sum >/dev/null 2>&1; then
		sha256() { sha256sum "$1" | cut -d' ' -f1; }
	elif command -v shasum >/dev/null 2>&1; then
		sha256() { shasum -a 256 "$1" | cut -d' ' -f1; }
	else
		die "sha256sum or shasum is needed to check the download"
	fi

	mkdir -p "$bin"
	tmp=$(mktemp -d "$bin/.acd-install.XXXXXX")
	trap 'rm -rf "$tmp"' EXIT
	trap 'exit 1' INT TERM

	pkg=ayyceedee-$arch-$os
	echo "Downloading $pkg.tar.gz from $base"
	fetch "$base/$pkg.tar.gz" "$tmp/$pkg.tar.gz" || die "could not download $base/$pkg.tar.gz"
	fetch "$base/SHA256SUMS" "$tmp/SHA256SUMS" || die "could not download $base/SHA256SUMS"

	want=$(awk -v f="$pkg.tar.gz" '$2 == f || $2 == "*" f { print $1 }' "$tmp/SHA256SUMS")
	got=$(sha256 "$tmp/$pkg.tar.gz")
	[ -n "$want" ] || die "$pkg.tar.gz is not in the release's SHA256SUMS"
	[ "$want" = "$got" ] || die "$pkg.tar.gz does not match its checksum (expected $want, got $got)"

	tar -xzf "$tmp/$pkg.tar.gz" -C "$tmp"
	[ -x "$tmp/$pkg/acd" ] || die "$pkg.tar.gz has no acd in it"

	# A rename swaps the file in one step, so an acd that is running keeps the old one.
	mv -f "$tmp/$pkg/acd" "$bin/acd"

	echo "Installed $("$bin/acd" --version) to $bin/acd"
	# The shell function runs the acd it finds on the PATH.
	case :$PATH: in
	*:"$bin":*) add_function ;;
	*) echo "$bin is not in your PATH. Add it to your shell's startup file, for example:
  export PATH=\"$bin:\$PATH\"
then run acd init --install to add the shell function that lets ayyceedee change your directory." ;;
	esac
}

# Offers to add the shell function to the startup file of the shell that ran this script, or
# if that isn't a shell acd init --install knows, the login shell.
add_function() {
	shell=$(shell_name "$(parent)")
	case $shell in
	bash | zsh | fish | nu | pwsh) ;;
	*) shell=$(shell_name "${SHELL:-}") ;;
	esac
	case $shell in
	bash | zsh | fish | nu | pwsh) ;;
	*)
		echo "ayyceedee changes your shell's directory with a shell function. Run acd init to see how to add it."
		return
		;;
	esac
	if [ -z "${ACD_NO_INIT:-}" ] && ask "Add the acd shell function to $shell's startup file? [Y/n] "; then
		"$bin/acd" init "$shell" --install && return
	fi
	echo "ayyceedee changes your shell's directory with a shell function. To add it to $shell's startup file, run:
  acd init $shell --install"
}

# The name of the program that ran this script.
parent() {
	if [ -r "/proc/$PPID/comm" ]; then
		cat "/proc/$PPID/comm"
	else
		ps -o comm= -p "$PPID" 2>/dev/null || true
	fi
}

# A shell's name from its path or process name, such as zsh from /bin/zsh or -zsh.
shell_name() {
	name=${1##*/}
	echo "${name#-}"
}

# Asks a question on the terminal, since curl has this script's standard input, and says
# whether the answer was yes. Enter is yes, and so is having no terminal to ask on.
ask() {
	(exec </dev/tty >/dev/tty) 2>/dev/null || return 0
	printf %s "$1" >/dev/tty
	read -r answer </dev/tty || answer=n
	case $answer in
	"" | [Yy]*) return 0 ;;
	*) return 1 ;;
	esac
}

die() {
	echo "ayyceedee install: $*" >&2
	exit 1
}

main "$@"
