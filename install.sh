#!/bin/sh
# Installs ayyceedee on Linux or macOS from its GitHub releases:
#   curl -fsSL https://raw.githubusercontent.com/ScriptSmith/ayyceedee/main/install.sh | sh
#
# ACD_VERSION picks a release (default: the latest), and ACD_PREFIX picks where it goes
# (default: ~/.local, so acd lands in ~/.local/bin). It then adds the acd shell function to the
# startup file of your login shell, with acd init --install, unless ACD_NO_INIT is set.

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

add_function() {
	shell=${SHELL:-}
	shell=${shell##*/}
	if [ -z "${ACD_NO_INIT:-}" ]; then
		case $shell in
		bash | zsh | fish | nu | pwsh) "$bin/acd" init "$shell" --install && return ;;
		esac
	fi
	echo "ayyceedee changes your shell's directory with a shell function. Run acd init to see how to add it."
}

die() {
	echo "ayyceedee install: $*" >&2
	exit 1
}

main "$@"
