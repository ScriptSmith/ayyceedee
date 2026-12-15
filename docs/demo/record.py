#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = ["fonttools>=4", "pyte>=0.8"]
# ///
"""Records docs/demo.svg: acd run on made-up sessions, in a sandbox with a home of its own.
The agent it resumes is agent.py, which stands in for a real one.

    cargo build --release && uv run docs/demo/record.py

It needs bwrap, which gives the sandbox its own /home and /tmp so that none of your own
sessions show; npx, which runs svg-term-cli to turn the recording into an SVG; and a Nerd Font,
3.5 or later, whose icons for the agents it draws into the SVG, so that readers need no such font.
"""

import argparse
import codecs
import fcntl
import hashlib
import html
import json
import os
import pty
import random
import re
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
from datetime import UTC, datetime
from pathlib import Path
from xml.sax.saxutils import escape

import pyte
from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.ttLib import TTFont

COLS, ROWS = 100, 21
HOME = "/home/demo"
REPO = Path(__file__).resolve().parents[2]
# The size of svg-term's font, and the width of a column in it.
FONT_SIZE = 1.67
CELL = FONT_SIZE * 0.6


# Agent, minutes since the session was last active, where it ran under ~, and its title.
SESSIONS = [
    ("claude", 2, "src/storefront", "Fix flaky checkout test"),
    ("codex", 14, "src/payments-api", "Retry failed webhook deliveries"),
    ("claude", 41, "src/infra", "Move CI to the new runners"),
    ("copilot", 75, "src/mobile-app", "Profile slow startup on Android"),
    ("gemini", 130, "src/payments-api", "Document the refunds endpoint"),
    ("opencode", 200, "src/storefront", "Move image uploads to a queue"),
    ("claude", 320, "src/payments-api", "Load test the charges endpoint"),
    ("cursor", 560, "src/storefront", "Tidy up the cart reducer"),
    ("goose", 1500, "src/mobile-app", "Set up release builds"),
    ("codex", 1700, "notes", "Summarise this week's incident notes"),
    ("claude", 2900, "src/infra", "Rotate staging database credentials"),
    ("claude", 4400, "src/payments-api", "Explain the ledger rounding bug"),
    ("opencode", 6000, "src/infra", "Plan the bucket migration"),
    ("claude", 8600, "src/storefront", "Add a dark mode toggle"),
]

# What was said in each, the user first.
SAID = {
    "Fix flaky checkout test": [
        "The checkout e2e test fails about one run in five on CI. Find out why and fix it.",
        (
            "It's a race. The test clicks Pay before the shipping quote comes back, so the total it checks "
            "is sometimes the old one. The failing runs and a timeline are in the scratchpad."
        ),
        "Make the test wait for the quote instead of sleeping.",
        (
            "Done: checkout.spec.ts waits for the quote response and the two-second sleep is gone. "
            "It passed 200 runs in a row with repro.sh."
        ),
    ],
    "Retry failed webhook deliveries": [
        "When a merchant's endpoint is down we drop the webhook. Retry with backoff.",
        (
            "Deliveries that fail now go on a retry queue with exponential backoff, up to 8 attempts "
            "over 24 hours. Each attempt is logged in delivery_attempts."
        ),
    ],
    "Move CI to the new runners": [
        "Move the CI workflows to the arm64 runners.",
        (
            "Four of the six workflows pass on the new runners. The image build needs a cross "
            "compiler first: should I add it to the base image or install it in the job?"
        ),
    ],
    "Profile slow startup on Android": [
        "Cold start on Android takes 4 seconds. Where does the time go?",
        "Most of it is the analytics SDK initialising on the main thread. The trace is in trace-summary.md.",
    ],
    "Document the refunds endpoint": [
        "Write reference docs for POST /refunds.",
        (
            "Added docs/refunds.md. It covers partial refunds, idempotency keys, and the "
            "refund.succeeded webhook that fires once the bank confirms."
        ),
    ],
    "Move image uploads to a queue": [
        "Product image uploads time out for large files. Move resizing off the request.",
        "Uploads now go straight to the bucket, and a worker makes the thumbnails.",
    ],
    "Load test the charges endpoint": [
        "Write a k6 load test for POST /charges, and send a burst of webhook events at the same time.",
        "loadtest/charges.js ramps to 500 requests a second. p99 latency stays under 180 ms.",
    ],
    "Tidy up the cart reducer": [
        "Split the cart reducer into smaller functions.",
        "Split it into five, with tests for each.",
    ],
    "Set up release builds": [
        "Set up signed release builds for both platforms.",
        "Both build and sign in CI now.",
    ],
    "Summarise this week's incident notes": [
        "Summarise incidents/*.md from this week.",
        "Three incidents, two from the same DNS change.",
    ],
    "Rotate staging database credentials": [
        "Rotate the staging database password.",
        "Rotated, and the services picked it up.",
    ],
    "Explain the ledger rounding bug": [
        "Why is the ledger a cent out on some days?",
        "Webhook payloads carry amounts in cents, but the importer parses them as floats.",
    ],
    "Plan the bucket migration": [
        "Plan moving the assets bucket to the new region.",
        "The plan is in MIGRATION.md.",
    ],
    "Add a dark mode toggle": [
        "Add a dark mode toggle to the header.",
        "Added, and it follows the system setting.",
    ],
}

# The sessions open in their agents, and what Claude Code says each is doing.
RUNNING = {
    "Fix flaky checkout test": "busy",
    "Move CI to the new runners": "idle",
    "Profile slow startup on Android": "open",
}

# The files in sessions' scratch or artifact directories.
FILES = {
    "Fix flaky checkout test": {
        "failing-runs.log": "".join(
            f"#{n}  FAIL  {9 + n % 7 + n % 10 / 10:4.1f}s  checkout.spec.ts: expected total $42.10, got $37.60\n"
            if n in (1821, 1826, 1830, 1834)
            else f"#{n}  pass  {38 + n % 7 + n % 10 / 10:4.1f}s  checkout.spec.ts\n"
            for n in range(1819, 1835)
        ),
        "repro.sh": "#!/bin/sh\nfor i in $(seq 200); do npx playwright test checkout || exit 1; done\n",
        "timeline.md": "# Checkout race\n\n1. quote request sent\n2. Pay clicked\n3. quote arrives\n",
    },
    "Profile slow startup on Android": {
        "trace-summary.md": "# Cold start\n\n| phase | ms |\n|---|---|\n| analytics init | 2140 |\n",
    },
}

STUBS = ["claude", "codex", "copilot", "gemini", "opencode", "cursor-agent", "goose"]

# The session the demo resumes, what it then says to the agent, and the agent's edit and answer,
# which agent.py shows.
RESUMED = "Explain the ledger rounding bug"
FOLLOW_UP = "Parse them as integers"
EDIT = ("importer.py", 14, 'amount = float(event["amount"])', 'amount = int(event["amount"])')
ANSWER = "Done. importer.py parses amounts as integer cents now, so the ledger's totals stay exact."

rng = random.Random(14)


def new_id():
    return str(uuid.UUID(int=rng.getrandbits(128), version=4))


def dumps(v):
    return json.dumps(v, separators=(",", ":"))


def iso(t):
    return datetime.fromtimestamp(t, UTC).isoformat(timespec="milliseconds").replace("+00:00", "Z")


def stamp(t, fmt):
    return datetime.fromtimestamp(t, UTC).strftime(fmt)


class Home:
    """The sandbox's /home/demo and /tmp, made under `root` on this side of it."""

    def __init__(self, root, acd, now, holders):
        self.acd = acd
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
        sessions = []
        for agent, ago, where, title in SESSIONS:
            updated = self.now - ago * 60
            created = updated - rng.randint(15, 70) * 60
            said = SAID[title]
            step = (updated - created) / len(said)
            s = {
                "agent": agent,
                "title": title,
                "cwd": f"{HOME}/{where}",
                "updated": updated,
                "created": created,
                "said": said,
                "times": [created + step * i for i in range(len(said))],
                "running": RUNNING.get(title),
                "files": FILES.get(title, {}),
            }
            (self.home / where).mkdir(parents=True, exist_ok=True)
            if builder := getattr(self, agent, None):
                builder(s)
            sessions.append(s)
        self.opencode_db([s for s in sessions if s["agent"] == "opencode"])
        self.goose_db([s for s in sessions if s["agent"] == "goose"])
        self.write(".config/ayyceedee/config.toml", 'icons = "nerd"\n')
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
        shutil.copy(self.acd, bin_dir / "acd")
        for name in STUBS:
            self.write(f".local/bin/{name}", "#!/bin/sh\n").chmod(0o755)
        resumed = next(s for s in sessions if s["title"] == RESUMED)
        shutil.copy(REPO / "docs/demo/agent.py", bin_dir / resumed["agent"])
        (bin_dir / resumed["agent"]).chmod(0o755)
        said = {"title": RESUMED, "said": resumed["said"][-2:], "edit": EDIT, "answer": ANSWER}
        self.write(".local/share/demo-agent.json", dumps(said))

    def claude(self, s):
        sid = new_id()
        project = s["cwd"].replace("/", "-")
        records = []
        for i, (text, t) in enumerate(zip(s["said"], s["times"])):
            user = i % 2 == 0
            content = text if user else [{"type": "text", "text": text}]
            records.append(
                {
                    "type": "user" if user else "assistant",
                    "message": {"role": "user" if user else "assistant", "content": content},
                    "cwd": s["cwd"],
                    "sessionId": sid,
                    "timestamp": iso(t),
                }
            )
        records.append({"type": "ai-title", "aiTitle": s["title"], "sessionId": sid})
        self.jsonl(f".claude/projects/{project}/{sid}.jsonl", records, s["updated"])
        if s["files"]:
            digest = hashlib.sha256(sid.encode()).digest()
            key = f"{int.from_bytes(digest[:8], 'big') % 10**12:012}"
            root = self.tmp / f"claude-{os.getuid()}"
            for name, text in s["files"].items():
                path = self.write(f"s/{key}/scratchpad/{name}", text, s["updated"], under=root)
                if name.endswith(".sh"):
                    path.chmod(0o755)
                    os.utime(path, (s["updated"], s["updated"]))
            for d in [root, *root.rglob("*")]:
                if d.is_dir():
                    d.chmod(0o700)
        if s["running"]:
            pid = self.holders.pop()
            self.write(f".claude/sessions/{pid}.json", dumps({"pid": pid, "sessionId": sid, "status": s["running"]}))

    def codex(self, s):
        sid = new_id()
        name = f"rollout-{stamp(s['created'], '%Y-%m-%dT%H-%M-%S')}-{sid}.jsonl"
        records = [
            {
                "timestamp": iso(s["created"]),
                "type": "session_meta",
                "payload": {"id": sid, "timestamp": iso(s["created"]), "cwd": s["cwd"], "originator": "codex_cli_rs"},
            }
        ]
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
        for name, text in s["files"].items():
            self.write(f"{d}/files/{name}", text, s["updated"])
        if s["running"]:
            self.write(f"{d}/inuse.{self.holders.pop()}.lock", "")

    def gemini(self, s):
        sid = new_id()
        slug = Path(s["cwd"]).name
        self.write(f".gemini/tmp/{slug}/.project_root", s["cwd"] + "\n")
        records = [
            {
                "sessionId": sid,
                "projectHash": hashlib.sha256(s["cwd"].encode()).hexdigest(),
                "startTime": iso(s["created"]),
                "lastUpdated": iso(s["updated"]),
                "summary": s["title"],
            }
        ]
        for i, (text, t) in enumerate(zip(s["said"], s["times"])):
            kind = "user" if i % 2 == 0 else "gemini"
            records.append({"id": f"m{i}", "timestamp": iso(t), "type": kind, "content": [{"text": text}]})
        name = f"session-{stamp(s['created'], '%Y-%m-%dT%H-%M')}-{sid[:8]}.jsonl"
        self.jsonl(f".gemini/tmp/{slug}/chats/{name}", records, s["updated"])

    def cursor(self, s):
        sid = new_id()
        cwd_hash = hashlib.md5(s["cwd"].encode()).hexdigest()
        meta = {
            "schemaVersion": 1,
            "createdAtMs": int(s["created"] * 1000),
            "updatedAtMs": int(s["updated"] * 1000),
            "hasConversation": True,
            "title": s["title"],
            "cwd": s["cwd"],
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
            sid = "ses_" + "".join(
                rng.choice("0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ") for _ in range(26)
            )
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
            rows.append(
                ("sessions", (sid, s["title"], "", s["cwd"], utc(s["created"]), utc(s["updated"]), "user", None))
            )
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
            f.writelines(json.dumps(event) + "\n" for event in self.events)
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
    r.wait_for("It's a race")
    time.sleep(3.5)
    r.send("\r")
    r.wait_for("scratchpad $")
    time.sleep(0.8)
    r.type("ls -lah", pause=0.2)
    r.send("\r")
    r.wait_for("timeline.md")
    time.sleep(2.5)
    r.type("tail failing-runs.log", pause=0.2)
    r.send("\r")
    r.wait_for("#1834")
    time.sleep(3)
    # svg-term scrolls one line too few at the bottom of the screen, so the picker would cover
    # the command line there.
    r.send("\x0c")
    time.sleep(0.6)

    r.type("acd -m webhook", pause=0.2)
    r.send("\r")
    r.wait_for("you:")
    time.sleep(3.5)
    for _ in range(3):
        r.send("\x1b[B")
        time.sleep(0.5)
    time.sleep(1)
    for _ in range(3):
        r.send("\t")
        time.sleep(0.6)
    time.sleep(1.2)
    r.send("\r")
    r.wait_for("? for shortcuts")
    time.sleep(2.5)
    r.type(FOLLOW_UP, pause=0.3)
    r.send("\r")
    r.wait_for(ANSWER[:30])
    time.sleep(3)
    r.type("/exit", pause=0.6)
    r.send("\r")
    r.wait_for("~/src/payments-api $")
    time.sleep(3)


def is_icon(ch):
    """Whether `ch` is in a private use area, where Nerd Fonts keep their icons."""
    return 0xE000 <= ord(ch) <= 0xF8FF or ord(ch) >= 0xF0000


def icon_font(icons):
    """An installed font with all of these icons."""
    charset = " ".join(f"{ord(c):x}" for c in icons)
    found = subprocess.run(
        ["fc-list", "--format", "%{file}\n", f":charset={charset}:style=Regular"],
        capture_output=True,
        text=True,
        check=True,
    ).stdout.splitlines()
    if not found:
        sys.exit("no installed font has the agents' icons: install a Nerd Font, 3.5 or later, or name one with --font")
    return Path(min(found))


def stand_ins(events):
    """Characters to record in place of the icons. svg-term counts a character outside the
    Basic Multilingual Plane as two columns, so those icons are swapped for unused ones inside it."""
    icons = sorted({c for _, _, text in events for c in text if is_icon(c)})
    free = (chr(cp) for cp in range(0xE000, 0xF900) if chr(cp) not in icons)
    return {c: c if ord(c) <= 0xFFFF else next(free) for c in icons}


def draw_icons(svg, font_path, icons):
    """Replaces the icons in the SVG's text with their outlines from the font. `icons` maps the
    character in the SVG to the icon it stands for."""
    font = TTFont(font_path)
    glyphs = font.getGlyphSet()
    cmap = font.getBestCmap()
    outlines = {}
    for shown, icon in icons.items():
        glyph = glyphs[cmap[ord(icon)]]
        pen, bounds = SVGPathPen(glyphs), BoundsPen(glyphs)
        glyph.draw(pen)
        glyph.draw(bounds)
        x0, y0, x1, y1 = bounds.bounds
        # As tall as a capital letter at most, and narrow enough to leave a gap before what follows.
        k = min(0.8 * FONT_SIZE / (y1 - y0), 1.5 * CELL / (x1 - x0))
        fit = f"scale({k:.6f} {-k:.6f}) translate({-(x0 + x1) / 2:.1f} {-(y0 + y1) / 2:.1f})"
        outlines[shown] = (fit, pen.getCommands())

    def redraw(m):
        attrs, content = m.group(1), html.unescape(m.group(2))
        if not any(c in outlines for c in content):
            return m.group(0)
        x = float(re.search(r'\bx="([^"]*)"', attrs).group(1)) if ' x="' in attrs else 0.0
        y = float(re.search(r'\by="([^"]*)"', attrs).group(1))
        style = re.sub(r'\s*\b[xy]="[^"]*"', "", attrs)
        out, col = [], 0
        for part in re.split(f"([{re.escape(''.join(outlines))}])", content):
            at = x + CELL * col
            col += len(part)
            if part in outlines:
                fit, d = outlines[part]
                # Centred on the icon's column and the space after it, and on capital letters' middle.
                move = f"translate({at + 0.85 * CELL:.3f} {y - 0.36 * FONT_SIZE:.3f}) {fit}"
                out.append(f'<path{style} transform="{move}" d="{d}"/>')
            elif part.strip():
                out.append(f'<text x="{at:.3f}" y="{y}"{style}>{escape(part)}</text>')
        return "".join(out)

    svg.write_text(re.sub(r"<text([^>]*)>([^<]*)</text>", redraw, svg.read_text()))


def draw_progress(svg):
    """Adds a bar below the terminal that fills as the recording plays, so that readers can see
    when it will start again. It takes as long as svg-term's animation, and starts with it."""
    text = svg.read_text()
    duration = re.search(r"animation-duration:([\d.]+)s", text).group(1)
    # The terminal is the <svg> with a viewBox; the bar goes 3 below it, as wide as its columns.
    term = re.search(r"<svg[^>]*viewBox[^>]*>", text).group(0)
    attr = lambda name: float(re.search(rf'\b{name}="([\d.]+)"', term).group(1))
    scale = attr("width") / float(re.search(r'viewBox="0 0 ([\d.]+)', term).group(1))
    x, y, w, h = attr("x"), attr("y") + attr("height") + 3, COLS * CELL * scale, 3
    bar = (
        "<style>@keyframes progress{from{transform:scaleX(0)}to{transform:scaleX(1)}}"
        f".progress{{animation:progress {duration}s linear infinite;transform-box:fill-box;transform-origin:0 0}}"
        "</style>"
        f'<rect x="{x:g}" y="{y:.2f}" width="{w:.2f}" height="{h}" rx="1.5" fill="rgb(55,61,71)"/>'
        f'<rect class="progress" x="{x:g}" y="{y:.2f}" width="{w:.2f}" height="{h}" rx="1.5" fill="rgb(111,119,131)"/>'
    )
    end = text.rindex("</svg>")
    svg.write_text(text[:end] + bar + text[end:])


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--acd", type=Path, default=REPO / "target/release/acd", help="the acd binary to record")
    parser.add_argument("--cast", type=Path, help="also keep the asciicast here")
    parser.add_argument("--font", type=Path, help="a Nerd Font to take the agents' icons from")
    parser.add_argument("--out", type=Path, default=REPO / "docs/demo.svg", help="where to write the SVG")
    args = parser.parse_args()
    if not args.acd.is_file():
        sys.exit(f"{args.acd} isn't there: run cargo build --release first")
    for tool in ["bwrap", "npx", "fc-list"]:
        if not shutil.which(tool):
            sys.exit(f"{tool} isn't installed")

    # Processes that stand in for the agents that have sessions open.
    holders = [subprocess.Popen(["sleep", "600"]) for _ in range(3)]
    with tempfile.TemporaryDirectory(prefix="acd-demo-") as work:
        work = Path(work)
        Home(work, args.acd, time.time(), [p.pid for p in holders]).build()
        argv = ["bwrap", "--ro-bind", "/", "/", "--dev-bind", "/dev", "/dev", "--proc", "/proc"]
        argv += ["--tmpfs", "/home", "--bind", str(work / "home"), HOME, "--bind", str(work / "tmp"), "/tmp"]
        argv += ["--chdir", f"{HOME}/src/storefront", "--die-with-parent", "--unshare-uts", "--hostname", "demo"]
        # Owners in ls -l show as demo, not as you.
        (work / "passwd").write_text(f"demo:x:{os.getuid()}:{os.getgid()}:demo:{HOME}:/bin/bash\n")
        (work / "group").write_text(f"demo:x:{os.getgid()}:\n")
        argv += ["--ro-bind", str(work / "passwd"), "/etc/passwd", "--ro-bind", str(work / "group"), "/etc/group"]
        argv += ["--clearenv", "--setenv", "HOME", HOME, "--setenv", "USER", "demo", "--setenv", "SHELL", "/bin/bash"]
        argv += ["--setenv", "PATH", f"{HOME}/.local/bin:/usr/local/bin:/usr/bin:/bin"]
        argv += ["--setenv", "TERM", "xterm-256color", "--setenv", "LANG", "C.UTF-8"]
        argv += ["/bin/bash", "--noprofile", "--rcfile", f"{HOME}/.bashrc", "-i"]
        r = Recorder(argv, {"PATH": os.environ["PATH"]})
        try:
            demo(r)
        finally:
            r.close()
            for p in holders:
                p.kill()

        swap = stand_ins(r.events)
        font = args.font or icon_font(swap)
        table = str.maketrans(swap)
        for event in r.events:
            event[2] = event[2].translate(table)
        cast = args.cast or work / "demo.cast"
        r.save(cast)
        # svg-term's optimizer gives different styles the same class name, so it is left out. Its
        # frames are a column apart too few, which one more column than the recording makes up for.
        svg_term = ["npx", "-y", "svg-term-cli@2.1.1", "--in", str(cast), "--out", str(args.out), "--window"]
        svg_term += ["--width", str(COLS + 1), "--height", str(ROWS), "--no-optimize"]
        subprocess.run(svg_term, check=True, env={**os.environ, "npm_config_loglevel": "error"})
        draw_icons(args.out, font, {shown: icon for icon, shown in swap.items()})
        draw_progress(args.out)
    print(f"wrote {args.out}")


if __name__ == "__main__":
    main()
