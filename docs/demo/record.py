#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["pyte>=0.8"]
# ///
"""Records docs/demo.svg: acd run on made-up sessions, in a sandbox with a home of its own.

    cargo build --release && uv run docs/demo/record.py

It needs bwrap, which gives the sandbox its own /home and /tmp so that none of your own
sessions show, and npx, which runs svg-term-cli to turn the recording into an SVG.
"""

import argparse
import codecs
import fcntl
import hashlib
import json
import os
import pty
import random
import select
import shutil
import sqlite3
import struct
import subprocess
import sys
import tempfile
import termios
import threading
import time
import uuid
from datetime import datetime, timezone
from pathlib import Path

import pyte

COLS, ROWS = 100, 21
HOME = "/home/demo"
REPO = Path(__file__).resolve().parents[2]

FLAKY = [
    "The checkout e2e test fails about one run in five on CI. Find out why and fix it.",
    "It's a race. The test clicks Pay before the shipping quote comes back, so the total it checks "
    "is sometimes the old one. The failing runs and a timeline are in the scratchpad.",
    "Make the test wait for the quote instead of sleeping.",
    "Done: checkout.spec.ts waits for the quote response and the two-second sleep is gone. "
    "It passed 200 runs in a row with repro.sh.",
]

SESSIONS = [
    {
        "agent": "claude", "ago": 2, "dir": "src/storefront", "title": "Fix flaky checkout test",
        "running": "busy", "said": FLAKY,
        "files": {
            "failing-runs.log": "run 1834  FAIL  expected $42.10, got $37.60\n",
            "repro.sh": "#!/bin/sh\nfor i in $(seq 200); do npx playwright test checkout || exit 1; done\n",
            "timeline.md": "# Checkout race\n\n1. quote request sent\n2. Pay clicked\n3. quote arrives\n",
        },
    },
    {
        "agent": "codex", "ago": 14, "dir": "src/payments-api", "title": "Retry failed webhook deliveries",
        "said": [
            "When a merchant's endpoint is down we drop the webhook. Retry with backoff.",
            "Deliveries that fail now go on a retry queue with exponential backoff, up to 8 attempts "
            "over 24 hours. Each attempt is logged in delivery_attempts.",
        ],
    },
    {
        "agent": "claude", "ago": 41, "dir": "src/infra", "title": "Move CI to the new runners",
        "running": "idle",
        "said": [
            "Move the CI workflows to the arm64 runners.",
            "Four of the six workflows pass on the new runners. The image build needs a cross "
            "compiler first: should I add it to the base image or install it in the job?",
        ],
    },
    {
        "agent": "copilot", "ago": 75, "dir": "src/mobile-app", "title": "Profile slow startup on Android",
        "running": "open",
        "said": [
            "Cold start on Android takes 4 seconds. Where does the time go?",
            "Most of it is the analytics SDK initialising on the main thread. The trace summary is "
            "in trace-summary.md.",
        ],
        "files": {"trace-summary.md": "# Cold start\n\n| phase | ms |\n|---|---|\n| analytics init | 2140 |\n"},
    },
    {
        "agent": "gemini", "ago": 130, "dir": "src/payments-api", "title": "Document the refunds endpoint",
        "said": [
            "Write reference docs for POST /refunds.",
            "Added docs/refunds.md. It covers partial refunds, idempotency keys, and the "
            "refund.succeeded webhook that fires once the bank confirms.",
        ],
    },
    {
        "agent": "opencode", "ago": 200, "dir": "src/storefront", "title": "Move image uploads to a queue",
        "said": [
            "Product image uploads time out for large files. Move resizing off the request.",
            "Uploads now go straight to the bucket, and a worker makes the thumbnails.",
        ],
    },
    {
        "agent": "claude", "ago": 320, "dir": "src/payments-api", "title": "Load test the charges endpoint",
        "said": [
            "Write a k6 load test for POST /charges, and send a burst of webhook events at the same time.",
            "loadtest/charges.js ramps to 500 requests a second. p99 latency stays under 180 ms.",
        ],
    },
    {
        "agent": "cursor", "ago": 560, "dir": "src/storefront", "title": "Tidy up the cart reducer",
        "said": ["Split the cart reducer into smaller functions.", "Split it into five, with tests for each."],
    },
    {
        "agent": "goose", "ago": 1500, "dir": "src/mobile-app", "title": "Set up release builds",
        "said": ["Set up signed release builds for both platforms.", "Both build and sign in CI now."],
    },
    {
        "agent": "codex", "ago": 1700, "dir": "notes", "title": "Summarise this week's incident notes",
        "said": ["Summarise incidents/*.md from this week.", "Three incidents, two from the same DNS change."],
    },
    {
        "agent": "claude", "ago": 2900, "dir": "src/infra", "title": "Rotate staging database credentials",
        "said": ["Rotate the staging database password.", "Rotated, and the services picked it up."],
    },
    {
        "agent": "copilot", "ago": 4400, "dir": "src/payments-api", "title": "Explain the ledger rounding bug",
        "said": [
            "Why is the ledger a cent out on some days?",
            "Webhook payloads carry amounts in cents, but the importer parses them as floats.",
        ],
    },
    {
        "agent": "opencode", "ago": 6000, "dir": "src/infra", "title": "Plan the bucket migration",
        "said": ["Plan moving the assets bucket to the new region.", "The plan is in MIGRATION.md."],
    },
    {
        "agent": "claude", "ago": 8600, "dir": "src/storefront", "title": "Add a dark mode toggle",
        "said": ["Add a dark mode toggle to the header.", "Added, and it follows the system setting."],
    },
]

STUBS = ["claude", "codex", "copilot", "gemini", "opencode", "cursor-agent", "goose"]

rng = random.Random(14)


def new_id():
    return str(uuid.UUID(int=rng.getrandbits(128), version=4))


def dumps(v):
    return json.dumps(v, separators=(",", ":"))


def iso(t):
    return datetime.fromtimestamp(t, timezone.utc).isoformat(timespec="milliseconds").replace("+00:00", "Z")


def stamp(t, fmt):
    return datetime.fromtimestamp(t, timezone.utc).strftime(fmt)


class Home:
    """The sandbox's /home/demo and /tmp, made under `root` on this side of it."""

    def __init__(self, root, now, holders):
        self.home = root / "home"
        self.tmp = root / "tmp"
        self.now = now
        self.holders = holders

    def write(self, rel, text, mtime=None, under=None):
        path = (under or self.home) / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
        if mtime:
            os.utime(path, (mtime, mtime))
        return path

    def jsonl(self, rel, records, mtime):
        self.write(rel, "".join(dumps(r) + "\n" for r in records), mtime)

    def db(self, rel, sql, rows):
        path = self.home / rel
        path.parent.mkdir(parents=True, exist_ok=True)
        with sqlite3.connect(path) as conn:
            conn.executescript(sql)
            for table, row in rows:
                conn.execute(f"insert into {table} values ({', '.join('?' * len(row))})", row)

    def build(self):
        for d in {s["dir"] for s in SESSIONS}:
            (self.home / d).mkdir(parents=True, exist_ok=True)
        for s in SESSIONS:
            s["updated"] = self.now - s["ago"] * 60
            s["created"] = s["updated"] - rng.randint(15, 70) * 60
            s["cwd"] = f"{HOME}/{s['dir']}"
            s["times"] = [s["created"] + (s["updated"] - s["created"]) * i / len(s["said"]) for i in range(len(s["said"]))]
            builder = getattr(self, s["agent"], None)
            if builder:
                builder(s)
        self.opencode_db([s for s in SESSIONS if s["agent"] == "opencode"])
        self.goose_db([s for s in SESSIONS if s["agent"] == "goose"])
        self.write(".config/ayyceedee/config.toml", 'icons = "none"\n')
        self.write(
            ".bashrc",
            "PS1='\\[\\e[1;34m\\]\\w\\[\\e[0m\\] \\$ '\n"
            "HISTFILE=/dev/null\n"
            "unset PROMPT_COMMAND\n"
            "alias ls='ls --color=auto'\n"
            'eval "$(acd init bash)"\n',
        )
        bin_dir = self.home / ".local/bin"
        bin_dir.mkdir(parents=True)
        shutil.copy(ACD, bin_dir / "acd")
        for name in STUBS:
            self.write(f".local/bin/{name}", "#!/bin/sh\n").chmod(0o755)

    def claude(self, s):
        sid = new_id()
        project = s["cwd"].replace("/", "-")
        records = []
        for i, (text, t) in enumerate(zip(s["said"], s["times"])):
            user = i % 2 == 0
            content = text if user else [{"type": "text", "text": text}]
            records.append({
                "type": "user" if user else "assistant",
                "message": {"role": "user" if user else "assistant", "content": content},
                "cwd": s["cwd"], "sessionId": sid, "timestamp": iso(t),
            })
        records.append({"type": "ai-title", "aiTitle": s["title"], "sessionId": sid})
        self.jsonl(f".claude/projects/{project}/{sid}.jsonl", records, s["updated"])
        if "files" in s:
            digest = hashlib.sha256(sid.encode()).digest()
            key = f"{int.from_bytes(digest[:8], 'big') % 10**12:012}"
            root = self.tmp / f"claude-{os.getuid()}"
            for name, text in s["files"].items():
                self.write(f"s/{key}/scratchpad/{name}", text, s["updated"], under=root)
            for d in [root, *root.rglob("*")]:
                if d.is_dir():
                    d.chmod(0o700)
        if "running" in s:
            pid = self.holders.pop()
            self.write(f".claude/sessions/{pid}.json", dumps({"pid": pid, "sessionId": sid, "status": s["running"]}))

    def codex(self, s):
        sid = new_id()
        name = f"rollout-{stamp(s['created'], '%Y-%m-%dT%H-%M-%S')}-{sid}.jsonl"
        records = [{
            "timestamp": iso(s["created"]), "type": "session_meta",
            "payload": {"id": sid, "timestamp": iso(s["created"]), "cwd": s["cwd"], "originator": "codex_cli_rs"},
        }]
        for i, (text, t) in enumerate(zip(s["said"], s["times"])):
            kind = "user_message" if i % 2 == 0 else "agent_message"
            records.append({"timestamp": iso(t), "type": "event_msg", "payload": {"type": kind, "message": text}})
        self.jsonl(f".codex/sessions/{stamp(s['created'], '%Y/%m/%d')}/{name}", records, s["updated"])
        with open(self.home / ".codex/session_index.jsonl", "a") as f:
            f.write(dumps({"id": sid, "thread_name": s["title"], "updated_at": iso(s["updated"])}) + "\n")

    def copilot(self, s):
        sid = new_id()
        d = f".copilot/session-state/{sid}"
        workspace = (
            f"id: {sid}\ncwd: {s['cwd']}\nname: {s['title']}\n"
            f"created_at: {iso(s['created'])}\nupdated_at: {iso(s['updated'])}\n"
        )
        self.write(f"{d}/workspace.yaml", workspace, s["updated"])
        records = [{"type": "session.start", "data": {"sessionId": sid}, "timestamp": iso(s["created"])}]
        for i, (text, t) in enumerate(zip(s["said"], s["times"])):
            kind = "user.message" if i % 2 == 0 else "assistant.message"
            records.append({"type": kind, "data": {"content": text}, "timestamp": iso(t)})
        self.jsonl(f"{d}/events.jsonl", records, s["updated"])
        for name, text in s.get("files", {}).items():
            self.write(f"{d}/files/{name}", text, s["updated"])
        if "running" in s:
            self.write(f"{d}/inuse.{self.holders.pop()}.lock", "")

    def gemini(self, s):
        sid = new_id()
        slug = Path(s["cwd"]).name
        self.write(f".gemini/tmp/{slug}/.project_root", s["cwd"] + "\n")
        records = [{
            "sessionId": sid, "projectHash": hashlib.sha256(s["cwd"].encode()).hexdigest(),
            "startTime": iso(s["created"]), "lastUpdated": iso(s["updated"]), "summary": s["title"],
        }]
        for i, (text, t) in enumerate(zip(s["said"], s["times"])):
            kind = "user" if i % 2 == 0 else "gemini"
            records.append({"id": f"m{i}", "timestamp": iso(t), "type": kind, "content": [{"text": text}]})
        name = f"session-{stamp(s['created'], '%Y-%m-%dT%H-%M')}-{sid[:8]}.jsonl"
        self.jsonl(f".gemini/tmp/{slug}/chats/{name}", records, s["updated"])

    def cursor(self, s):
        sid = new_id()
        cwd_hash = hashlib.md5(s["cwd"].encode()).hexdigest()
        meta = {
            "schemaVersion": 1, "createdAtMs": int(s["created"] * 1000), "updatedAtMs": int(s["updated"] * 1000),
            "hasConversation": True, "title": s["title"], "cwd": s["cwd"],
        }
        self.write(f".cursor/chats/{cwd_hash}/{sid}/meta.json", dumps(meta), s["updated"])
        records = [
            {"role": "user" if i % 2 == 0 else "assistant", "message": {"content": [{"type": "text", "text": text}]}}
            for i, text in enumerate(s["said"])
        ]
        slug = s["cwd"].strip("/").replace("/", "-")
        self.jsonl(f".cursor/projects/{slug}/agent-transcripts/{sid}/{sid}.jsonl", records, s["updated"])

    def opencode_db(self, sessions):
        rows = []
        for s in sessions:
            sid = "ses_" + "".join(rng.choice("0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ") for _ in range(26))
            ms = lambda t: int(t * 1000)
            rows.append(("session_v2", (sid, None, s["cwd"], s["title"], ms(s["created"]), ms(s["updated"]), None)))
            for i, text in enumerate(s["said"]):
                mid = f"msg_{sid[4:]}{i}"
                if i % 2 == 0:
                    rows.append(("session_message", (mid, sid, "user", i, dumps({"text": text}))))
                else:
                    rows.append(("session_message", (mid, sid, "assistant", i, "{}")))
                    rows.append(("session_part", (f"prt_{mid[4:]}", mid, "text", dumps({"text": text}))))
        self.db(
            ".local/share/opencode/opencode.db",
            "create table session_v2 (id text primary key, parent_id text, directory text, title text, "
            "time_created integer, time_updated integer, time_archived integer);"
            "create table session_message (id text primary key, session_id text, type text, seq integer, data text);"
            "create table session_part (id text primary key, message_id text, type text, data text);",
            rows,
        )

    def goose_db(self, sessions):
        rows = []
        for n, s in enumerate(sessions):
            sid = f"{stamp(s['created'], '%Y%m%d')}_{n + 1}"
            utc = lambda t: stamp(t, "%Y-%m-%d %H:%M:%S")
            rows.append(("sessions", (sid, s["title"], "", s["cwd"], utc(s["created"]), utc(s["updated"]), "user", None)))
            for i, text in enumerate(s["said"]):
                role = "user" if i % 2 == 0 else "assistant"
                rows.append(("messages", (sid, role, dumps([{"type": "text", "text": text}]))))
        self.db(
            ".local/share/goose/sessions/sessions.db",
            "create table sessions (id text primary key, name text, description text, working_dir text, "
            "created_at text, updated_at text, session_type text, archived_at text);"
            "create table messages (session_id text, role text, content_json text);",
            rows,
        )


class Recorder:
    """A terminal in a pty, emulated by pyte so that acd's questions about where the cursor is
    get answers, with everything it prints kept as an asciicast."""

    def __init__(self, argv, env):
        self.screen = pyte.Screen(COLS, ROWS)
        self.stream = pyte.ByteStream(self.screen)
        self.events = []
        self.lock = threading.Lock()
        self.decoder = codecs.getincrementaldecoder("utf-8")("replace")
        pid, self.fd = pty.fork()
        if pid == 0:
            fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
            os.execvpe(argv[0], argv, env)
        self.pid = pid
        self.screen.write_process_input = lambda reply: os.write(self.fd, reply.encode())
        self.start = time.monotonic()
        self.reader = threading.Thread(target=self.read, daemon=True)
        self.reader.start()

    def read(self):
        while True:
            ready, _, _ = select.select([self.fd], [], [], 0.1)
            if not ready:
                continue
            try:
                data = os.read(self.fd, 65536)
            except OSError:
                return
            if not data:
                return
            with self.lock:
                self.events.append([round(time.monotonic() - self.start, 3), "o", self.decoder.decode(data)])
                self.stream.feed(data)

    def text(self):
        with self.lock:
            return "\n".join(self.screen.display)

    def wait_for(self, text, timeout=10):
        end = time.monotonic() + timeout
        while text not in self.text():
            if time.monotonic() > end:
                sys.exit(f"timed out waiting for {text!r}; the screen shows:\n{self.text()}")
            time.sleep(0.05)

    def send(self, keys):
        os.write(self.fd, keys.encode())

    def type(self, text, pause=0.35):
        for ch in text:
            self.send(ch)
            time.sleep(rng.uniform(0.06, 0.14))
        time.sleep(pause)

    def save(self, path):
        header = {"version": 2, "width": COLS, "height": ROWS, "env": {"TERM": "xterm-256color"}}
        with open(path, "w") as f:
            f.write(json.dumps(header) + "\n")
            for event in self.events:
                f.write(json.dumps(event) + "\n")
            # An event at the end, so that the last frame stays up until the recording loops.
            f.write(json.dumps([self.end, "o", ""]) + "\n")

    def close(self):
        self.end = round(time.monotonic() - self.start, 3)
        os.kill(self.pid, 9)
        os.waitpid(self.pid, 0)


def demo(r):
    """What the recording shows."""
    r.wait_for("~/src/storefront $")
    time.sleep(0.8)
    r.type("acd", pause=0.2)
    r.send("\r")
    r.wait_for("tab: action")
    time.sleep(2.2)
    for _ in range(2):
        r.send("\x1b[B")
        time.sleep(0.45)
    time.sleep(0.4)
    r.type("flaky", pause=1.2)
    r.send("\x1f")
    r.wait_for("messages")
    time.sleep(3.5)
    r.send("\r")
    r.wait_for("scratchpad $")
    time.sleep(0.8)
    r.type("ls", pause=0.2)
    r.send("\r")
    r.wait_for("timeline.md")
    time.sleep(2.5)

    r.type("acd", pause=0.2)
    r.send("\r")
    r.wait_for("tab: action")
    time.sleep(1.2)
    r.send("\x13")
    time.sleep(0.6)
    r.type("webhook", pause=0.3)
    r.wait_for("you:")
    time.sleep(3)
    for _ in range(2):
        r.send("\t")
        time.sleep(0.8)
    time.sleep(1)
    r.send("\r")
    r.wait_for("~/src/payments-api $")
    time.sleep(3)


def main():
    global ACD
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--acd", type=Path, default=REPO / "target/release/acd", help="the acd binary to record")
    parser.add_argument("--cast", type=Path, help="also keep the asciicast here")
    parser.add_argument("--out", type=Path, default=REPO / "docs/demo.svg", help="where to write the SVG")
    args = parser.parse_args()
    ACD = args.acd
    if not ACD.is_file():
        sys.exit(f"{ACD} isn't there: run cargo build --release first")
    for tool in ["bwrap", "npx"]:
        if not shutil.which(tool):
            sys.exit(f"{tool} isn't installed")

    # Processes that stand in for the agents that have sessions open.
    holders = [subprocess.Popen(["sleep", "600"]) for _ in range(3)]
    with tempfile.TemporaryDirectory(prefix="acd-demo-") as work:
        work = Path(work)
        Home(work, time.time(), [p.pid for p in holders]).build()
        cast = args.cast or work / "demo.cast"
        argv = [
            "bwrap", "--ro-bind", "/", "/", "--dev-bind", "/dev", "/dev", "--proc", "/proc",
            "--tmpfs", "/home", "--bind", str(work / "home"), HOME, "--bind", str(work / "tmp"), "/tmp",
            "--chdir", f"{HOME}/src/storefront", "--die-with-parent", "--unshare-uts", "--hostname", "demo", "--clearenv",
            "--setenv", "HOME", HOME, "--setenv", "USER", "demo", "--setenv", "SHELL", "/bin/bash",
            "--setenv", "PATH", f"{HOME}/.local/bin:/usr/local/bin:/usr/bin:/bin",
            "--setenv", "TERM", "xterm-256color", "--setenv", "LANG", "C.UTF-8",
            "/bin/bash", "--noprofile", "--rcfile", f"{HOME}/.bashrc", "-i",
        ]
        r = Recorder(argv, {"PATH": os.environ["PATH"]})
        try:
            demo(r)
        finally:
            r.close()
            for p in holders:
                p.kill()
        r.save(cast)
        # svg-term's optimizer gives different styles the same class name, so leave it out.
        subprocess.run(
            ["npx", "-y", "svg-term-cli@2.1.1", "--in", str(cast), "--out", str(args.out), "--window",
             "--width", str(COLS), "--height", str(ROWS), "--no-optimize"],
            check=True,
            env={**os.environ, "npm_config_loglevel": "error"},
        )
    print(f"wrote {args.out}")


if __name__ == "__main__":
    main()
