# Installing acd

This page covers the install script, the npm and PyPI packages, release archives, which also work on Windows, where the script doesn't run, and Cargo. Each of them installs the `acd` program. The install script also adds [its shell function](usage.md#setup) when it can; after the others, run `acd init --install`.

## With the install script

```sh
curl -fsSL https://raw.githubusercontent.com/ScriptSmith/ayyceedee/main/install.sh | sh
```

The script works on Linux and macOS. It downloads the latest release for this machine, checks it against the release's `SHA256SUMS` and puts `acd` in `~/.local/bin`. `curl ... | ACD_VERSION=0.1.0 sh` installs a particular release, and `ACD_PREFIX` puts it somewhere other than `~/.local`.

When the directory it put `acd` in is on your `PATH` and your login shell, `$SHELL`, is bash, zsh, fish, nushell or PowerShell, the script then runs `acd init SHELL --install` to add the shell function to that shell's startup file. `ACD_NO_INIT=1` skips this. Otherwise it says what to run instead.

## With npm, uv or pipx

The `ayyceedee` packages on npm and PyPI work on Linux, macOS and Windows. They are called ayyceedee because acd is taken on both, and they install the program as both `acd` and `ayyceedee`. `npx` and `uvx` run it without installing it:

```sh
npx ayyceedee
uvx ayyceedee
```

The shell function runs the `acd` on your `PATH`, so it needs acd installed:

```sh
npm install -g ayyceedee
uv tool install ayyceedee    # or: pipx install ayyceedee
```

Each package holds all six release builds of acd (Linux on x86_64, aarch64 and armv7, macOS on aarch64 and x86_64, and Windows on x86_64) and a small launcher that runs the one for this machine. Windows on Arm runs the x86_64 build under emulation.

## From a release archive

Take an archive from the [releases page](https://github.com/ScriptSmith/ayyceedee/releases). There are static builds for x86_64, aarch64 and armv7 Linux, builds for x86_64 and aarch64 macOS, and an x86_64 build for Windows. Each archive holds `acd`, or `acd.exe` on Windows, with the README, the docs and the licenses. Put `acd` in a directory on your `PATH`:

```sh
curl -L https://github.com/ScriptSmith/ayyceedee/releases/latest/download/acd-x86_64-linux.tar.gz |
  tar -xz -C ~/.local/bin --strip-components=1 acd-x86_64-linux/acd
```

## Windows

Unzip `acd-x86_64-windows.zip` and add the folder it makes to your `PATH`. Windows 11 on Arm runs the x86_64 build under emulation.

## macOS

If you download a macOS archive with a web browser, macOS won't run the unsigned binary until you clear the quarantine flag with `xattr -dr com.apple.quarantine` on the unpacked folder.

## With Cargo

```sh
cargo install ayyceedee
```

The crate has the same name as the other packages, and installs the `acd` command. It builds SQLite from source, so it needs a C compiler.
