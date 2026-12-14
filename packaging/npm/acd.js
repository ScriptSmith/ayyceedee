#!/usr/bin/env node
// Runs the acd build for this system from the package directory.

"use strict";

const { spawn } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");

const builds = {
  "linux x64": "acd-x86_64",
  "linux arm64": "acd-aarch64",
  "linux arm": "acd-armv7",
  "darwin x64": "acd-macos-x86_64",
  "darwin arm64": "acd-macos-aarch64",
  "win32 x64": "acd-windows-x86_64.exe",
  // Windows on Arm runs the x86_64 build under emulation.
  "win32 arm64": "acd-windows-x86_64.exe",
};

const system = `${process.platform} ${process.arch}`;
if (!builds[system]) {
  console.error(`acd: there is no ayyceedee build for ${system}`);
  process.exit(1);
}
const exe = path.join(__dirname, builds[system]);

if (process.platform !== "win32") {
  try {
    fs.accessSync(exe, fs.constants.X_OK);
  } catch {
    // The installer dropped the executable bits.
    try {
      fs.chmodSync(exe, fs.statSync(exe).mode | 0o111);
    } catch {}
  }
}

const child = spawn(exe, process.argv.slice(2), { stdio: "inherit", argv0: "acd" });
child.on("error", (e) => {
  console.error(`acd: cannot run ${exe}: ${e.message}`);
  process.exit(1);
});

// The terminal sends ctrl-c and ctrl-\ to acd too, and acd ignores them while a pager or agent
// it runs has the terminal. So signals pass on to acd, and this waits for it to exit rather than
// leaving it running. On Windows the console sends Ctrl-C and Ctrl-Break to acd itself.
if (process.platform === "win32") {
  for (const sig of ["SIGINT", "SIGBREAK"]) {
    process.on(sig, () => {});
  }
} else {
  for (const sig of ["SIGINT", "SIGQUIT", "SIGTERM", "SIGHUP"]) {
    process.on(sig, () => child.kill(sig));
  }
}

child.on("exit", (code, signal) => {
  if (signal) {
    process.removeAllListeners(signal);
    process.kill(process.pid, signal);
    process.exit(128 + (os.constants.signals[signal] || 0));
  }
  process.exit(code);
});
