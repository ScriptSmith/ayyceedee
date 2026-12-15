#!/usr/bin/python3 -I
"""Stands in for a coding agent in the demo, when acd resumes one of its sessions. Its screen is
laid out as a terminal agent's is, without any product's name or logo: the session's last
exchange, then one message typed in, a made-up edit and an answer, until /exit.

record.py copies it into the sandbox, with what it shows in ~/.local/share/demo-agent.json.
"""

import json
import os
import shutil
import sys
import termios
import time
import tty
from pathlib import Path

DATA = json.loads((Path.home() / ".local/share/demo-agent.json").read_text())
COLS, ROWS = shutil.get_terminal_size()


def fg(r, g, b):
    return f"\x1b[38;2;{r};{g};{b}m"


def bg(r, g, b):
    return f"\x1b[48;2;{r};{g};{b}m"


OFF, BOLD = "\x1b[0m", "\x1b[1m"
GRAY, RULE, WHITE = fg(153, 153, 153), fg(136, 136, 136), fg(255, 255, 255)
ACCENT, GREEN = fg(177, 185, 249), fg(78, 186, 101)
SPINNER = "⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏"


def user(text):
    return f"{bg(55, 55, 55)}{GRAY}❯ {WHITE}{text}{' ' * (COLS - 2 - len(text))}{OFF}"


def agent(text, bullet=WHITE):
    return f"{bullet}●{OFF} {text}"


def diff(n, sign, code, color):
    line = f"      {n} {sign}     {code}"
    return f"{color}{WHITE}{line}{' ' * (COLS - 4 - len(line))}{OFF}"


class Screen:
    def __init__(self):
        place = os.getcwd().replace(str(Path.home()), "~", 1)
        self.said = ["", f"  {BOLD}{DATA['title']}{OFF}", f"  {GRAY}{place}{OFF}", ""]
        self.said += [user(DATA["said"][0]), "", agent(DATA["said"][1]), ""]
        self.typed = ""
        self.working = None

    def draw(self):
        bottom = []
        if self.typed.startswith("/"):
            bottom.append(f"  {ACCENT}❯ /exit{' ' * 30}Exit{OFF}")
        bottom += [f"{RULE}{'─' * COLS}{OFF}", f"❯ {self.typed}", f"{RULE}{'─' * COLS}{OFF}"]
        hint = "esc to interrupt" if self.working else "? for shortcuts"
        bottom.append(f"  {GRAY}{hint}{OFF}")
        rows = list(self.said)
        if self.working:
            glyph = SPINNER[int((time.monotonic() - self.working) * 8) % len(SPINNER)]
            seconds = int(time.monotonic() - self.working)
            rows.append(f"{ACCENT}{glyph} Working…{OFF} {GRAY}({seconds}s){OFF}")
        room = ROWS - len(bottom)
        rows = rows[-room:] + [""] * (room - len(rows))
        out = "\x1b[?25l\x1b[H" + "\r\n".join(f"{row}\x1b[K" for row in rows + bottom)
        if not self.working:
            out += f"\x1b[{ROWS - 2};{3 + len(self.typed)}H\x1b[?25h"
        os.write(1, out.encode())

    def wait(self, seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            self.draw()
            time.sleep(0.125)

    def answer(self, message):
        self.said += [user(message), ""]
        self.working = time.monotonic()
        self.wait(1.4)
        name, n, old, new = DATA["edit"]
        self.said += [
            agent(f"{BOLD}Update{OFF}({name})", bullet=GREEN),
            f"  {GRAY}⎿  Updated {name} with {BOLD}1{OFF}{GRAY} addition and {BOLD}1{OFF}{GRAY} removal{OFF}",
            diff(n, "-", old, bg(92, 37, 45)),
            diff(n, "+", new, bg(37, 82, 48)),
            "",
        ]
        self.wait(1.2)
        self.working = None
        self.said += [agent(DATA["answer"]), ""]
        self.draw()


def main():
    sid = sys.argv[sys.argv.index("--resume") + 1]
    saved = termios.tcgetattr(0)
    tty.setraw(0)
    os.write(1, b"\x1b[?1049h\x1b[2J")
    screen = Screen()
    try:
        screen.draw()
        while True:
            for ch in os.read(0, 64).decode(errors="ignore"):
                if ch == "\x03":
                    return
                if ch == "\r":
                    message, screen.typed = screen.typed, ""
                    if message == "/exit":
                        return
                    if message:
                        screen.answer(message)
                elif ch == "\x7f":
                    screen.typed = screen.typed[:-1]
                elif ch.isprintable():
                    screen.typed += ch
            screen.draw()
    finally:
        termios.tcsetattr(0, termios.TCSADRAIN, saved)
        name = Path(sys.argv[0]).name
        os.write(1, f"\x1b[?25h\x1b[?1049lResume this session with:\n{name} --resume {sid}\n".encode())


if __name__ == "__main__":
    main()
