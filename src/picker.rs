//! The interactive list of sessions.

use std::collections::HashMap;
use std::io::{self, IsTerminal, Write};
use std::str::FromStr;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use std::{fmt, mem};

use jiff::Timestamp;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{
    self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::{Command, cursor, execute, terminal};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::{Frame, Terminal, TerminalOptions, Viewport};

use crate::actions;
pub use crate::config::Icons;
use crate::filter::{Haystack, Query};
use crate::messages::{self, Hit, Message, Searchable, Word};
use crate::session::{Action, Agent, Dest, Running, Session};
use crate::util;
use crate::when;

/// How long the hint for a key stays lit after the key is pressed.
const LIT: Duration = Duration::from_millis(700);

/// How much of the terminal the picker takes: room for a number of sessions, or a percentage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Height {
    Sessions(u16),
    Percent(u16),
}

impl Default for Height {
    fn default() -> Height {
        Height::Sessions(20)
    }
}

impl FromStr for Height {
    type Err = String;
    fn from_str(s: &str) -> Result<Height, String> {
        let bad = || format!("{s:?}: expected a number of sessions, 1 or more, or a percentage such as 50%");
        match s.strip_suffix('%') {
            Some(p) => p.parse().ok().filter(|p| (1..=100).contains(p)).map(Height::Percent).ok_or_else(bad),
            None => s.parse().ok().filter(|&n| n >= 1).map(Height::Sessions).ok_or_else(bad),
        }
    }
}

impl Height {
    fn fullscreen(self) -> bool {
        self == Height::Percent(100)
    }

    /// The lines to take on a terminal `rows` tall, for `items` sessions.
    fn lines(self, rows: u16, items: usize) -> u16 {
        let want = match self {
            Height::Sessions(n) => n.saturating_add(CHROME),
            Height::Percent(p) => (u32::from(rows) * u32::from(p) / 100) as u16,
        };
        let needed = u16::try_from(items).unwrap_or(u16::MAX).saturating_add(CHROME);
        want.min(needed).min(rows).max(CHROME + 1)
    }
}

/// The prompt line and the footer.
const CHROME: u16 = 2;

/// How soon a second click must come to make a double click, as in fzf.
const DOUBLE_CLICK: Duration = Duration::from_millis(500);

pub enum Outcome {
    Chosen(usize, Action),
    /// Copy what the action gives, rather than doing it.
    Copy(usize, Action),
    Cancelled,
}

/// How the picker starts out.
pub struct Options {
    pub action: Action,
    /// Whether to search what was said too.
    pub deep: bool,
    pub limit: Option<usize>,
    pub height: Height,
    pub icons: Icons,
    /// Whether to mark the sessions that are open in their agents now.
    pub status: bool,
    /// Whether to start with the preview shown.
    pub preview: bool,
    /// Whether to take clicks and the wheel from the mouse.
    pub mouse: bool,
}

struct Picker<'a> {
    sessions: &'a [Session],
    haystacks: Vec<Haystack>,
    query: Query,
    input: Vec<char>,
    cursor: usize,
    visible: Vec<usize>,
    selected: usize,
    offset: usize,
    /// Where the picker, its list and the preview were last drawn.
    area: Rect,
    list: Rect,
    pane: Option<Rect>,
    /// The session last clicked, and when, to tell a double click by.
    clicked: Option<(Instant, usize)>,
    /// Whether the button held down made a double click, which chooses when let go.
    double: bool,
    action: Action,
    /// The key whose hint at the top is lit, and when it was pressed.
    pressed: Option<(&'static str, Instant)>,
    /// Whether typing also looks in what was said in sessions.
    deep: bool,
    words: Vec<Word>,
    /// Each session's messages, once read.
    texts: Vec<Option<Searchable>>,
    read: usize,
    reader: Option<mpsc::Receiver<(usize, Searchable)>>,
    /// The messages that matched, for sessions that are shown for what was said in them.
    hits: HashMap<usize, Hit>,
    /// The most sessions to show.
    limit: Option<usize>,
    /// Whether each agent's program is installed, as found.
    installed: HashMap<Agent, bool>,
    icons: Icons,
    status: bool,
    preview: Preview,
    now: Timestamp,
    color: bool,
}

pub fn pick(sessions: &[Session], query: &str, options: &Options) -> Result<Outcome, String> {
    let &Options { height, preview, mouse, .. } = options;
    let mut picker = Picker::new(sessions, query, options);

    let _tty = TtyStdout::take()
        .map_err(|_| "there is no terminal to show the picker in; --latest and --list need none".to_string())?;
    let (_, rows) = terminal::size().map_err(|e| format!("could not read the terminal's size: {e}"))?;
    // With the preview shown from the start, the picker takes all the height it may.
    let items = if preview { usize::MAX } else { sessions.len() };
    let viewport = if height.fullscreen() { Viewport::Fullscreen } else { Viewport::Inline(height.lines(rows, items)) };
    terminal::enable_raw_mode().map_err(|e| format!("could not set up the terminal: {e}"))?;
    let restore = Restore { fullscreen: height.fullscreen(), mouse };
    std::panic::set_hook(Box::new(move |info| {
        Restore::undo(height.fullscreen(), mouse);
        eprintln!("{info}");
    }));
    if height.fullscreen() {
        execute!(io::stdout(), terminal::EnterAlternateScreen).map_err(|e| e.to_string())?;
    }
    if mouse {
        execute!(io::stdout(), MouseReports(true)).map_err(|e| e.to_string())?;
    }
    let mut term = Terminal::with_options(CrosstermBackend::new(io::stdout()), TerminalOptions { viewport })
        .map_err(|e| format!("could not set up the terminal: {e}"))?;

    let outcome = picker.run(&mut term).map_err(|e| e.to_string());
    if !height.fullscreen() {
        let area = term.get_frame().area();
        let _ = term.clear();
        let _ = term.set_cursor_position(Position::new(0, area.y));
    }
    drop(term);
    drop(restore);
    outcome
}

impl<'a> Picker<'a> {
    fn new(sessions: &'a [Session], query: &str, options: &Options) -> Picker<'a> {
        let &Options { action, deep, limit, icons, status, preview, .. } = options;
        let mut picker = Picker {
            sessions,
            haystacks: sessions.iter().map(Haystack::new).collect(),
            query: if deep { Query::exact(query) } else { Query::fuzzy(query) },
            input: query.chars().collect(),
            cursor: query.chars().count(),
            visible: Vec::new(),
            selected: 0,
            offset: 0,
            area: Rect::default(),
            list: Rect::default(),
            pane: None,
            clicked: None,
            double: false,
            action,
            pressed: None,
            deep,
            words: Vec::new(),
            texts: (0..sessions.len()).map(|_| None).collect(),
            read: 0,
            reader: None,
            hits: HashMap::new(),
            limit,
            installed: HashMap::new(),
            icons,
            status,
            preview: Preview::default(),
            now: Timestamp::now(),
            color: std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()),
        };
        if deep {
            picker.start_reading();
        }
        if preview {
            picker.toggle_preview();
        }
        picker.refilter(false);
        picker
    }

    fn run(&mut self, term: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<Outcome> {
        loop {
            term.draw(|f| self.draw(f))?;
            // While messages are being read, wake now and then to show what they match.
            let busy = self.reader.is_some() || self.preview.pending.is_some();
            let mut wait = if busy { Duration::from_millis(80) } else { Duration::from_secs(60) };
            if let Some((_, at)) = self.pressed {
                wait = wait.min(LIT.saturating_sub(at.elapsed()));
            }
            if event::poll(wait)?
                && let Some(outcome) = match event::read()? {
                    Event::Key(key) if key.kind != KeyEventKind::Release => self.key(key),
                    Event::Mouse(mouse) => self.mouse(mouse),
                    _ => None,
                }
            {
                return Ok(outcome);
            }
            self.receive();
        }
    }

    fn key(&mut self, key: KeyEvent) -> Option<Outcome> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        let page = usize::from(self.list.height.max(1));
        let hint = match key.code {
            KeyCode::Tab | KeyCode::BackTab => Some("tab"),
            KeyCode::Char('r') if ctrl => Some("^r"),
            KeyCode::Char('y') if ctrl => Some("^y"),
            KeyCode::Char('/' | '7' | '_') if ctrl => Some("^/"),
            KeyCode::Char('s') if ctrl => Some("^s"),
            _ => None,
        };
        if let Some(hint) = hint {
            self.pressed = Some((hint, Instant::now()));
        }
        match key.code {
            KeyCode::Enter => return self.choose(self.action),
            KeyCode::Char('r') if ctrl => {
                // When it can't be done, the footer says why.
                self.action = Action::Resume;
                return self.choose(Action::Resume);
            }
            KeyCode::Char('y') if ctrl => {
                let &i = self.visible.get(self.selected)?;
                return self.problem(i, self.action).is_none().then_some(Outcome::Copy(i, self.action));
            }
            KeyCode::Esc => return Some(Outcome::Cancelled),
            KeyCode::Char('c' | 'g' | 'q') if ctrl => return Some(Outcome::Cancelled),
            KeyCode::Char('d') if ctrl && self.input.is_empty() => return Some(Outcome::Cancelled),
            KeyCode::Char('s') if ctrl => self.toggle_deep(),
            // Ctrl-/ comes as ctrl-7 or ctrl-_ from most terminals.
            KeyCode::Char('/' | '7' | '_') if ctrl => self.toggle_preview(),
            KeyCode::Up if shift => self.scroll_preview(-3),
            KeyCode::Down if shift => self.scroll_preview(3),
            KeyCode::PageUp if shift => self.scroll_preview(-(page as isize)),
            KeyCode::PageDown if shift => self.scroll_preview(page as isize),
            KeyCode::Tab => self.action = self.action.next(),
            KeyCode::BackTab => self.action = self.action.previous(),
            KeyCode::Up => self.move_by(-1),
            KeyCode::Char('p' | 'k') if ctrl => self.move_by(-1),
            KeyCode::Down => self.move_by(1),
            KeyCode::Char('n' | 'j') if ctrl => self.move_by(1),
            KeyCode::PageUp => self.move_by(-(page as isize)),
            KeyCode::PageDown => self.move_by(page as isize),
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Char('b') if ctrl => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.input.len()),
            KeyCode::Char('f') if ctrl => self.cursor = (self.cursor + 1).min(self.input.len()),
            KeyCode::Home => self.cursor = 0,
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::End => self.cursor = self.input.len(),
            KeyCode::Char('e') if ctrl => self.cursor = self.input.len(),
            KeyCode::Backspace if alt => self.delete_word(),
            KeyCode::Char('w') if ctrl => self.delete_word(),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Char('h') if ctrl => self.backspace(),
            KeyCode::Delete => self.delete(),
            KeyCode::Char('d') if ctrl => self.delete(),
            KeyCode::Char('u') if ctrl => {
                self.input.drain(..self.cursor);
                self.cursor = 0;
                self.refilter(false);
            }
            KeyCode::Char(c) if !ctrl && !alt => {
                self.input.insert(self.cursor, c);
                self.cursor += 1;
                self.refilter(false);
            }
            _ => {}
        }
        None
    }

    /// The wheel moves through the list or scrolls the preview, a click selects a session or
    /// moves the cursor in the query, and a double click chooses, as in fzf.
    fn mouse(&mut self, mouse: MouseEvent) -> Option<Outcome> {
        let at = Position::new(mouse.column, mouse.row);
        let over_pane = self.pane.is_some_and(|p| p.contains(at));
        match mouse.kind {
            MouseEventKind::ScrollUp if over_pane => self.scroll_preview(-3),
            MouseEventKind::ScrollDown if over_pane => self.scroll_preview(3),
            MouseEventKind::ScrollUp if self.area.contains(at) => self.move_by(-1),
            MouseEventKind::ScrollDown if self.area.contains(at) => self.move_by(1),
            MouseEventKind::Down(MouseButton::Left) => self.click(at),
            MouseEventKind::Up(MouseButton::Left) if mem::take(&mut self.double) => return self.choose(self.action),
            _ => {}
        }
        None
    }

    fn click(&mut self, at: Position) {
        self.double = false;
        if at.y == self.area.y && self.area.contains(at) {
            self.cursor = cursor_at(&self.input, at.x.saturating_sub(self.area.x + 2));
        } else if self.list.contains(at) {
            let n = self.offset + usize::from(at.y - self.list.y);
            let Some(&i) = self.visible.get(n) else { return };
            self.selected = n;
            self.double = self.clicked.is_some_and(|(when, last)| last == i && when.elapsed() < DOUBLE_CLICK);
            self.clicked = if self.double { None } else { Some((Instant::now(), i)) };
        }
    }

    /// Chooses the selected session for `action`, unless the footer says it can't be done.
    fn choose(&mut self, action: Action) -> Option<Outcome> {
        let &i = self.visible.get(self.selected)?;
        self.problem(i, action).is_none().then_some(Outcome::Chosen(i, action))
    }

    /// Why `action` can't be done for session `i`, if it can't.
    fn problem(&mut self, i: usize, action: Action) -> Option<String> {
        let s = &self.sessions[i];
        match action {
            Action::Go(dest) => match s.dir(dest) {
                Some((kind, dir)) => (kind != Dest::Files && !dir.is_dir()).then(|| "gone".to_string()),
                None => Some(s.no_memory()),
            },
            Action::Resume => {
                let Some(cmd) = s.resume_command() else {
                    return Some(format!("ayyceedee can't resume {} sessions", s.agent.product()));
                };
                let installed = *self.installed.entry(s.agent).or_insert_with(|| util::on_path(&cmd[0]));
                if !installed {
                    return Some(format!("{} is not installed", cmd[0]));
                }
                let gone = s.cwd.as_deref().is_some_and(|c| !c.is_dir());
                gone.then(|| "its directory is gone".to_string())
            }
            Action::Read => s.transcript.is_none().then(|| "no conversation to show".to_string()),
            Action::Id => None,
        }
    }

    fn toggle_deep(&mut self) {
        self.deep = !self.deep;
        let text: String = self.input.iter().collect();
        self.query = if self.deep { Query::exact(&text) } else { Query::fuzzy(&text) };
        if self.deep {
            self.start_reading();
        }
        self.refilter(true);
    }

    fn start_reading(&mut self) {
        if self.reader.is_some() || self.read > 0 {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let sessions = self.sessions.to_vec();
        std::thread::spawn(move || messages::read_each(&sessions, |i, text| tx.send((i, text)).is_ok()));
        self.reader = Some(rx);
    }

    fn toggle_preview(&mut self) {
        let p = &mut self.preview;
        p.shown = !p.shown;
        if p.shown && p.request.is_none() {
            // One session at a time, on a thread of its own, skipping those passed over.
            let (request, requests) = mpsc::channel::<usize>();
            let (reply, replies) = mpsc::channel();
            let sessions = self.sessions.to_vec();
            std::thread::spawn(move || {
                while let Ok(mut i) = requests.recv() {
                    while let Ok(later) = requests.try_recv() {
                        i = later;
                    }
                    if reply.send((i, messages::read(&sessions[i]))).is_err() {
                        break;
                    }
                }
            });
            p.request = Some(request);
            p.replies = Some(replies);
        }
    }

    fn scroll_preview(&mut self, n: isize) {
        self.preview.scroll = self.preview.scroll.saturating_add_signed(n);
    }

    /// Takes in the messages read since last time.
    fn receive(&mut self) {
        if let Some(replies) = &self.preview.replies {
            while let Ok((i, said)) = replies.try_recv() {
                if self.preview.pending == Some(i) {
                    self.preview.pending = None;
                }
                self.preview.read.insert(i, said);
            }
        }
        let Some(reader) = &self.reader else { return };
        let mut got = false;
        loop {
            match reader.try_recv() {
                Ok((i, text)) => {
                    self.texts[i] = Some(text);
                    self.read += 1;
                    got = true;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.reader = None;
                    break;
                }
            }
        }
        if got && self.deep && !self.words.is_empty() {
            self.refilter(true);
        }
    }

    fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.input.remove(self.cursor);
            self.refilter(false);
        }
    }

    fn delete(&mut self) {
        if self.cursor < self.input.len() {
            self.input.remove(self.cursor);
            self.refilter(false);
        }
    }

    fn delete_word(&mut self) {
        let mut start = self.cursor;
        while start > 0 && self.input[start - 1] == ' ' {
            start -= 1;
        }
        while start > 0 && self.input[start - 1] != ' ' {
            start -= 1;
        }
        self.input.drain(start..self.cursor);
        self.cursor = start;
        self.refilter(false);
    }

    /// Works out which sessions match what is typed. With `keep`, the selected session stays
    /// selected if it still matches, as when more messages have been read.
    fn refilter(&mut self, keep: bool) {
        let chosen = self.visible.get(self.selected).copied();
        let text: String = self.input.iter().collect();
        self.query.set(&text);
        self.words = Word::parse(&text);
        self.hits.clear();
        if self.deep {
            // Every word in what is shown or in what was said, newest session first.
            let none = Searchable::default();
            let mut visible = Vec::new();
            for (i, h) in self.haystacks.iter().enumerate() {
                let text = self.texts[i].as_ref().unwrap_or(&none);
                if let Some(hit) = text.find(&self.words, &h.text) {
                    visible.push(i);
                    if let Some(hit) = hit {
                        self.hits.insert(i, hit);
                    }
                }
            }
            self.visible = visible;
        } else {
            let (query, haystacks) = (&mut self.query, &self.haystacks);
            let mut scored: Vec<(u32, usize)> =
                (0..haystacks.len()).filter_map(|i| Some((query.score(&haystacks[i])?, i))).collect();
            // Best match first, and the newest of equal matches, as the sessions come newest first.
            scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
            self.visible = scored.into_iter().map(|(_, i)| i).collect();
        }
        if let Some(n) = self.limit {
            self.visible.truncate(n);
        }
        let kept = chosen.filter(|_| keep).and_then(|c| self.visible.iter().position(|&i| i == c));
        self.selected = kept.unwrap_or(0);
        if kept.is_none() {
            self.offset = 0;
        }
    }

    fn move_by(&mut self, n: isize) {
        let last = self.visible.len().saturating_sub(1);
        self.selected = self.selected.saturating_add_signed(n).min(last);
    }

    fn style(&self, s: Style) -> Style {
        if self.color { s } else { Style::default().add_modifier(s.add_modifier) }
    }

    fn draw(&mut self, f: &mut Frame) {
        let area = f.area();
        self.area = area;
        self.list = Rect::default();
        self.pane = None;
        if area.height < CHROME + 1 || area.width < 10 {
            return;
        }
        let mut list = Rect { y: area.y + 1, height: area.height - CHROME, ..area };
        // The preview takes the right of the list, or all of it on a narrow terminal.
        let pane = self.preview.shown.then(|| {
            let w = if area.width < 70 { area.width } else { (area.width * 45 / 100).max(30) };
            list.width -= w.min(list.width);
            Rect { x: area.right() - w, width: w, ..list }
        });
        let rows = list.height as usize;
        (self.list, self.pane) = (list, pane);
        if self.selected < self.offset {
            self.offset = self.selected;
        } else if self.selected >= self.offset + rows {
            self.offset = self.selected + 1 - rows;
        }

        // Prompt, keys and count.
        let mut status = format!(" {}/{} ", self.visible.len(), self.sessions.len());
        if self.deep && self.reader.is_some() {
            status = format!(" reading messages {}/{} ·{status}", self.read, self.sessions.len());
        }
        let search = if self.deep { "titles only" } else { "messages too" };
        let hints = [("tab", "action"), ("^r", "resume"), ("^y", "copy"), ("^/", "preview"), ("^s", search)];
        let lit = match self.pressed {
            Some((key, at)) if at.elapsed() < LIT => Some(key),
            _ => {
                self.pressed = None;
                None
            }
        };
        let input: String = self.input.iter().collect();
        let mark = if self.deep { "» " } else { "> " };
        let mark_color = if self.deep { Color::Magenta } else { Color::Cyan };
        let prompt = Line::from(vec![
            Span::styled(mark, self.style(Style::new().fg(mark_color).add_modifier(Modifier::BOLD))),
            Span::raw(input.clone()),
        ]);
        f.render_widget(prompt, Rect { height: 1, ..area });
        let typed = 2 + input.chars().count() + 2;
        let dim = self.style(Style::new().fg(Color::DarkGray));
        let on = self.style(Style::new().fg(Color::Black).bg(Color::Cyan).add_modifier(Modifier::BOLD));
        let mut right = vec![Span::styled(status, dim)];
        let keys: Vec<Span> = hints
            .iter()
            .map(|&(key, does)| Span::styled(format!(" {key}: {does} "), if lit == Some(key) { on } else { dim }))
            .collect();
        let width = |spans: &[Span]| spans.iter().map(|s| s.content.chars().count()).sum::<usize>();
        if (area.width as usize) > typed + width(&right) + width(&keys) {
            right.splice(0..0, keys);
        }
        let right_w = width(&right) as u16;
        if (area.width as usize) > typed + right_w as usize {
            let at = Rect { x: area.x + area.width - right_w, y: area.y, width: right_w, height: 1 };
            f.render_widget(Line::from(right), at);
        }
        let cursor_x = area.x + 2 + self.input[..self.cursor].iter().map(|c| char_width(*c)).sum::<u16>();
        f.set_cursor_position(Position::new(cursor_x.min(area.right() - 1), area.y));

        // Sessions. Directories take up to a third of the width, or a fifth when what was said
        // is shown too.
        let shown = self.visible[self.offset..(self.offset + rows).min(self.visible.len())].to_vec();
        let said = shown.iter().any(|i| self.hits.contains_key(i));
        let place_w = shown
            .iter()
            .map(|&i| self.haystacks[i].place.chars().count())
            .max()
            .unwrap_or(0)
            .min(list.width as usize / if said { 5 } else { 3 });
        // For what was said, titles take up to a quarter of what is left, and it starts in
        // the same column on each row.
        let room = (list.width as usize).saturating_sub(self.fixed_w() + place_w + 2);
        let with_hits = || shown.iter().filter(|i| self.hits.contains_key(i));
        let layout = Layout {
            place_w,
            title_w: with_hits()
                .map(|&i| self.haystacks[i].title.chars().count())
                .max()
                .unwrap_or(0)
                .min((room / 4).max(12)),
            who_w: with_hits().map(|i| self.who(&self.hits[i], self.sessions[*i].agent).len()).max().unwrap_or(0),
        };
        if list.width > 0 {
            for (row, &i) in shown.iter().enumerate() {
                let line = self.row(i, self.offset + row == self.selected, &layout, list.width as usize);
                f.render_widget(line, Rect { y: list.y + row as u16, height: 1, ..list });
            }
        }
        if let Some(pane) = pane {
            self.draw_preview(f, pane);
        }

        // What enter does, at the bottom, however few sessions are shown.
        let footer = Rect { y: list.bottom(), height: 1, ..area };
        let line = self.footer(area.width as usize);
        f.render_widget(line, footer);
    }

    /// The selected session's details and conversation, in `pane`.
    fn draw_preview(&mut self, f: &mut Frame, pane: Rect) {
        let Some(&i) = self.visible.get(self.selected) else { return };
        let dim = self.style(Style::new().fg(Color::DarkGray));
        // A line between it and the list, when they are side by side.
        let text = if pane.x > f.area().x {
            for y in pane.y..pane.bottom() {
                f.render_widget(Span::styled("│", dim), Rect { y, width: 1, height: 1, ..pane });
            }
            Rect { x: pane.x + 2, width: pane.width.saturating_sub(2), ..pane }
        } else {
            pane
        };
        if text.width < 4 {
            return;
        }
        if !self.preview.read.contains_key(&i)
            && self.preview.pending != Some(i)
            && let Some(request) = &self.preview.request
            && request.send(i).is_ok()
        {
            self.preview.pending = Some(i);
        }
        let lines = self.preview_lines(i, text.width as usize);
        let loaded = self.preview.read.contains_key(&i) || self.sessions[i].transcript.is_none();
        if self.preview.of != Some(i) && !loaded {
            self.preview.scroll = 0;
        } else if self.preview.of != Some(i) {
            // A new session: from the top, or from the message that matched.
            self.preview.of = Some(i);
            self.preview.scroll = 0;
            if let Some(hit) = self.hits.get(&i) {
                let who = lines.iter().position(|l| l.0 == Kind::Who(hit.index)).unwrap_or(0);
                let needle = hit.line[hit.at..hit.at + hit.len].to_lowercase();
                let at = lines[who..].iter().position(|l| l.0 == Kind::Said && l.1.to_lowercase().contains(&needle));
                // A couple of lines before it, to show where it is.
                self.preview.scroll = at.map_or(who, |n| (who + n).saturating_sub(2).max(who));
            }
        }
        let last = lines.len().saturating_sub(text.height as usize);
        self.preview.scroll = self.preview.scroll.min(last);
        let s = &self.sessions[i];
        let needle = self.hits.get(&i).map(|h| h.line[h.at..h.at + h.len].to_lowercase());
        let hl = self.style(Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD | Modifier::UNDERLINED));
        for (row, (kind, line)) in lines.iter().skip(self.preview.scroll).take(text.height as usize).enumerate() {
            let style = match kind {
                Kind::Title => Style::new().add_modifier(Modifier::BOLD),
                Kind::Meta => dim,
                Kind::Who(_) if line == "you" => Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
                Kind::Who(_) => Style::new().fg(agent_color(s.agent)).add_modifier(Modifier::BOLD),
                Kind::Said => Style::new(),
            };
            let at = Rect { y: text.y + row as u16, height: 1, ..text };
            let marked = match (&needle, kind) {
                (Some(needle), Kind::Said) => occurrences(line, needle),
                _ => Vec::new(),
            };
            f.render_widget(Line::from(highlight(line, &marked, self.style(style), hl)), at);
        }
    }

    /// The preview of session `i`, wrapped to `width`: kept, as wrapping a long conversation
    /// takes a while.
    fn preview_lines(&mut self, i: usize, width: usize) -> std::rc::Rc<Vec<(Kind, String)>> {
        let read = self.preview.read.get(&i);
        if let Some((key, lines)) = &self.preview.wrapped
            && *key == (i, width, read.is_some())
        {
            return lines.clone();
        }
        let s = &self.sessions[i];
        let mut lines = Vec::new();
        let title = if s.title.is_empty() { "(untitled)" } else { &s.title };
        for line in actions::wrap(title, width).lines() {
            lines.push((Kind::Title, line.to_string()));
        }
        lines.push((Kind::Meta, fit_right(&format!("{} · {}", s.agent.product(), s.id), width)));
        if let Some(cwd) = &s.cwd {
            lines.push((Kind::Meta, fit_left(&util::tilde(cwd), width)));
        }
        let ago = |t| match when::ago(t, self.now).as_str() {
            "now" => "now".to_string(),
            ago => format!("{ago} ago"),
        };
        let mut about = vec![format!("active {}", ago(s.updated))];
        if let Some(created) = s.created {
            about.insert(0, format!("started {}", ago(created)));
        }
        about.extend(running_words(s.running).map(str::to_string));
        match read {
            Some(said) => about.push(format!("{} messages", said.len())),
            None if s.transcript.is_some() => about.push("reading…".into()),
            None => about.push("no conversation".into()),
        }
        lines.push((Kind::Meta, fit_right(&about.join(" · "), width)));
        for (n, m) in read.into_iter().flatten().enumerate() {
            lines.push((Kind::Said, String::new()));
            lines.push((Kind::Who(n), if m.user { "you".into() } else { s.agent.name().into() }));
            for line in actions::wrap(&m.text, width).lines() {
                lines.push((Kind::Said, line.to_string()));
            }
        }
        let lines = std::rc::Rc::new(lines);
        self.preview.wrapped = Some(((i, width, read.is_some()), lines.clone()));
        lines
    }

    /// What enter does: the actions tab moves between, and what the chosen one would do.
    fn footer(&mut self, width: usize) -> Line<'static> {
        let Some(&i) = self.visible.get(self.selected) else { return Line::default() };
        let problem = self.problem(i, self.action);
        let s = &self.sessions[i];
        let on = self.style(Style::new().fg(Color::Black).bg(Color::Cyan).add_modifier(Modifier::BOLD));
        let off = self.style(Style::new().fg(Color::DarkGray));
        let dim = self.style(Style::new().add_modifier(Modifier::DIM));
        let warn = self.style(Style::new().fg(Color::Yellow));
        let menu = width >= 78;
        let mut spans = Vec::new();
        let mut used = 0;
        for action in Action::ALL {
            if action != self.action && !menu {
                continue;
            }
            let name = action.name();
            used += name.len() + 2;
            let style = if action == self.action { on } else { off };
            spans.push(Span::styled(format!(" {name} "), style));
        }
        let hint = if menu { String::new() } else { format!("  tab: {}", self.action.next().name()) };
        // Whether the session is open now, in words, at the right.
        let (state, state_style) = match (self.status, s.running) {
            (false, _) => (String::new(), off),
            (true, Some(running)) => {
                let (mark, color) = running_mark(Some(running));
                let product = s.agent.product();
                let words = match running {
                    _ if width < 120 => running_words(Some(running)).unwrap_or_default().to_string(),
                    Running::Working => format!("{product} is working on it"),
                    Running::Waiting => format!("{product} is waiting for you"),
                    Running::Open => format!("open in {product}"),
                };
                let end = if hint.is_empty() { " " } else { "" };
                (format!("  {mark} {words}{end}"), self.style(Style::new().fg(color)))
            }
            (true, None) if s.agent.tells_running() => {
                (format!("  not open{}", if hint.is_empty() { " " } else { "" }), off)
            }
            (true, None) => (String::new(), off),
        };
        let state_w = state.chars().count();
        let room = width.saturating_sub(used + 1 + hint.len() + state_w);
        spans.push(Span::raw(" "));
        let (what, note) = match self.action {
            Action::Go(dest) => match s.dir(dest) {
                Some((kind, dir)) => {
                    let note = match (kind, dir.is_dir()) {
                        (Dest::Files, false) => "  (made when chosen)".to_string(),
                        (_, false) => "  (gone)".to_string(),
                        (Dest::Cwd, true) if kind != dest => {
                            format!("  (where it ran: {} keeps no files)", s.agent.name())
                        }
                        (Dest::State, true) if kind != dest => "  (its records: where it ran is unknown)".to_string(),
                        _ => String::new(),
                    };
                    (fit_left(&util::tilde(dir), room.saturating_sub(note.chars().count())), note)
                }
                None if s.agent.keeps_memory() => (String::new(), "no memory saved".to_string()),
                None => (String::new(), "keeps no memory".to_string()),
            },
            Action::Resume => match (s.resume_command(), &s.cwd) {
                (Some(cmd), cwd) => {
                    let place = cwd.as_deref().map(|c| format!(" in {}", util::tilde(c))).unwrap_or_default();
                    let note = problem.as_ref().map(|p| format!("  ({p})")).unwrap_or_default();
                    let room = room.saturating_sub(note.chars().count());
                    (fit_right(&format!("{}{place}", cmd.join(" ")), room), note)
                }
                (None, _) => (String::new(), problem.clone().unwrap_or_default()),
            },
            Action::Read => match (&s.transcript, &self.texts[i]) {
                (None, _) => (String::new(), "no conversation to show".to_string()),
                (_, Some(text)) => (format!("show the conversation, {} messages", text.len()), String::new()),
                (_, None) => ("show the conversation".to_string(), String::new()),
            },
            Action::Id => (fit_right(&s.id, room), String::new()),
        };
        spans.push(Span::styled(what, dim));
        spans.push(Span::styled(note, warn));
        if !hint.is_empty() || state_w > 0 {
            let shown: usize = spans.iter().map(|s| s.content.chars().count()).sum();
            spans.push(Span::raw(" ".repeat(width.saturating_sub(shown + state_w + hint.len()))));
            spans.push(Span::styled(state, state_style));
            spans.push(Span::styled(hint, off));
        }
        Line::from(spans)
    }

    /// The width of the columns before the directory: the selection mark, the agent, whether
    /// it is open now and how long ago it was active.
    fn fixed_w(&self) -> usize {
        let agent = if icon(self.icons, Agent::Claude).is_some() { 2 } else { 9 };
        1 + agent + usize::from(self.status) + 6
    }

    /// Who said a message that matched.
    fn who(&self, hit: &Hit, agent: Agent) -> String {
        if hit.user { "you: ".into() } else { format!("{}: ", agent.name()) }
    }

    fn row(&mut self, i: usize, selected: bool, layout: &Layout, width: usize) -> Line<'static> {
        let place_w = layout.place_w;
        let s = &self.sessions[i];
        let indices = self.query.indices(&self.haystacks[i]);
        let h = &self.haystacks[i];
        let [agent_hl, place_hl, title_hl] = h.split(&indices);
        let base = if selected {
            self.style(Style::new().bg(Color::Indexed(236))).add_modifier(Modifier::BOLD)
        } else {
            Style::new()
        };
        let hl = self.style(base.fg(Color::Yellow).add_modifier(Modifier::BOLD | Modifier::UNDERLINED));

        let mut spans =
            vec![if selected { Span::styled("▌", self.style(Style::new().fg(Color::Cyan))) } else { Span::raw(" ") }];
        let agent_style = self.style(base.fg(agent_color(s.agent)));
        match icon(self.icons, s.agent) {
            Some(icon) => spans.push(Span::styled(format!("{icon} "), agent_style)),
            None => spans.extend(highlight(&format!("{:<9}", h.agent), &agent_hl, agent_style, hl)),
        }
        if self.status {
            let (mark, color) = running_mark(s.running);
            spans.push(Span::styled(mark.to_string(), self.style(base.fg(color))));
        }
        spans.push(Span::styled(
            format!("{:>4}  ", when::ago(s.updated, self.now)),
            self.style(base.fg(Color::DarkGray)),
        ));

        let (place, shift) = fit_left_shift(&h.place, place_w);
        let place_hl: Vec<u32> =
            place_hl.iter().filter_map(|&j| (j as usize).checked_sub(shift).map(|j| j as u32)).collect();
        let place = format!("{place:<place_w$}  ");
        spans.extend(highlight(&place, &place_hl, self.style(base.fg(Color::Blue)), hl));

        let room = width.saturating_sub(self.fixed_w() + place_w + 2);
        let hit = self.hits.get(&i);
        let title_w = if hit.is_some() { layout.title_w } else { room };
        let title = fit_right(&h.title, title_w);
        let title_style = if s.title.is_empty() { base.add_modifier(Modifier::DIM) } else { base };
        spans.extend(highlight(&title, &title_hl, self.style(title_style), hl));
        if let Some(hit) = hit {
            let pad = title_w.saturating_sub(title.chars().count());
            let who = format!("{}  {:<w$}", " ".repeat(pad), self.who(hit, s.agent), w = layout.who_w);
            let (snippet, at, len) = hit.snippet(room.saturating_sub(title_w + 2 + layout.who_w));
            let marked: Vec<u32> = (at..at + len).map(|j| j as u32).collect();
            spans.push(Span::styled(who, self.style(base.fg(Color::DarkGray))));
            spans.extend(highlight(&snippet, &marked, self.style(base.fg(Color::Gray)), hl));
        }
        Line::from(spans)
    }
}

/// The conversation of the selected session, beside the list.
#[derive(Default)]
struct Preview {
    shown: bool,
    /// The messages of each session read so far.
    read: HashMap<usize, Vec<Message>>,
    request: Option<mpsc::Sender<usize>>,
    replies: Option<mpsc::Receiver<(usize, Vec<Message>)>>,
    /// The session last asked for, until its messages come.
    pending: Option<usize>,
    /// The session shown, and how far down it is scrolled, in lines.
    of: Option<usize>,
    scroll: usize,
    /// The lines last shown, for the session, width, and whether its messages had come.
    #[allow(clippy::type_complexity)]
    wrapped: Option<((usize, usize, bool), std::rc::Rc<Vec<(Kind, String)>>)>,
}

/// What a line of the preview is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Title,
    Meta,
    /// Who said message n.
    Who(usize),
    Said,
}

/// What a session that is open is doing, in words.
fn running_words(running: Option<Running>) -> Option<&'static str> {
    match running? {
        Running::Working => Some("working now"),
        Running::Waiting => Some("waiting for you"),
        Running::Open => Some("open now"),
    }
}

/// The widths of the columns that vary.
struct Layout {
    place_w: usize,
    /// For sessions shown for what was said in them.
    title_w: usize,
    who_w: usize,
}

/// The agent's icon. Nerd Fonts 3.5 and later have Claude's, OpenAI's (for Codex) and
/// Copilot's; the other agents get one that suits them. The Unicode ones are stand-ins in
/// shapes that most fonts have.
pub fn icon(icons: Icons, agent: Agent) -> Option<char> {
    let (nerd, unicode) = match agent {
        Agent::Claude => ('\u{ec82}', '✻'),
        Agent::Codex => ('\u{ec81}', '❀'),
        Agent::Copilot => ('\u{ec1e}', '◉'),
        Agent::Opencode => ('\u{f018d}', '▣'),
        Agent::Gemini => ('\u{f0ae2}', '✦'),
        Agent::Qwen => ('\u{f0c1c}', '◈'),
        Agent::Goose => ('\u{f15c6}', '◍'),
        Agent::Cursor => ('\u{f01a7}', '⬢'),
        Agent::Crush => ('\u{f08d0}', '♥'),
        Agent::Droid => ('\u{f06a9}', '◆'),
        Agent::Pi => ('\u{f03ff}', 'π'),
        Agent::Kiro => ('\u{f02a0}', '☁'),
    };
    match icons {
        Icons::Auto | Icons::None => None,
        Icons::Nerd => Some(nerd),
        Icons::Unicode => Some(unicode),
    }
}

/// The mark for a session that is open in its agent, and its colour.
pub fn running_mark(running: Option<Running>) -> (char, Color) {
    match running {
        Some(Running::Working) => ('●', Color::Green),
        Some(Running::Waiting) => ('○', Color::Yellow),
        Some(Running::Open) => ('◎', Color::Cyan),
        None => (' ', Color::Reset),
    }
}

fn agent_color(agent: Agent) -> Color {
    match agent {
        Agent::Claude => Color::LightRed,
        Agent::Codex => Color::Green,
        Agent::Copilot => Color::Magenta,
        Agent::Opencode => Color::Cyan,
        Agent::Gemini => Color::LightBlue,
        Agent::Qwen => Color::Indexed(141),
        Agent::Goose => Color::LightYellow,
        Agent::Cursor => Color::White,
        Agent::Crush => Color::LightMagenta,
        Agent::Droid => Color::Red,
        Agent::Pi => Color::LightGreen,
        Agent::Kiro => Color::LightCyan,
    }
}

/// The character positions in `line` of each match of `needle`, which is in lower case.
fn occurrences(line: &str, needle: &str) -> Vec<u32> {
    let lower = line.to_lowercase();
    if needle.is_empty() || lower.len() != line.len() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (at, _) in lower.match_indices(needle) {
        let start = line[..at].chars().count() as u32;
        out.extend(start..start + needle.chars().count() as u32);
    }
    out
}

/// `text` in spans, with the characters at `indices` in `hl`.
fn highlight(text: &str, indices: &[u32], style: Style, hl: Style) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut run = String::new();
    let mut run_hl = false;
    for (i, c) in text.chars().enumerate() {
        let is_hl = indices.binary_search(&(i as u32)).is_ok();
        if is_hl != run_hl && !run.is_empty() {
            spans.push(Span::styled(std::mem::take(&mut run), if run_hl { hl } else { style }));
        }
        run_hl = is_hl;
        run.push(c);
    }
    if !run.is_empty() {
        spans.push(Span::styled(run, if run_hl { hl } else { style }));
    }
    spans
}

/// Where the cursor goes for a click `x` columns into `input`: before the character clicked.
fn cursor_at(input: &[char], x: u16) -> usize {
    let mut right = 0;
    input
        .iter()
        .take_while(|&&c| {
            right += char_width(c);
            right <= x
        })
        .count()
}

fn char_width(c: char) -> u16 {
    ratatui::text::Span::raw(c.to_string()).width() as u16
}

/// `s` cut to `width` characters at the end, with an ellipsis.
pub fn fit_right(s: &str, width: usize) -> String {
    if s.chars().count() <= width {
        return s.to_string();
    }
    let mut out: String = s.chars().take(width.saturating_sub(1)).collect();
    if width > 0 {
        out.push('…');
    }
    out
}

/// `s` cut to `width` characters at the start, with an ellipsis, so the end of a path shows.
pub fn fit_left(s: &str, width: usize) -> String {
    fit_left_shift(s, width).0
}

/// fit_left, and how many characters of `s` were dropped before the ellipsis.
fn fit_left_shift(s: &str, width: usize) -> (String, usize) {
    let n = s.chars().count();
    if n <= width {
        return (s.to_string(), 0);
    }
    if width == 0 {
        return (String::new(), n);
    }
    let skip = n - (width - 1);
    (std::iter::once('…').chain(s.chars().skip(skip)).collect(), skip - 1)
}

/// Asks the terminal to report the mouse's clicks and wheel, or to stop. fzf asks for the same;
/// crossterm's EnableMouseCapture asks for every move of the mouse too.
struct MouseReports(bool);

impl Command for MouseReports {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        // Normal tracking, in SGR's encoding, which has no limit on columns and rows.
        f.write_str(if self.0 { "\x1b[?1000h\x1b[?1006h" } else { "\x1b[?1006l\x1b[?1000l" })
    }

    #[cfg(windows)]
    fn execute_winapi(&self) -> io::Result<()> {
        if self.0 { event::EnableMouseCapture.execute_winapi() } else { event::DisableMouseCapture.execute_winapi() }
    }

    #[cfg(windows)]
    fn is_ansi_code_supported(&self) -> bool {
        false
    }
}

/// Puts the terminal back as it was.
struct Restore {
    fullscreen: bool,
    mouse: bool,
}

impl Restore {
    fn undo(fullscreen: bool, mouse: bool) {
        let mut out = io::stdout();
        if mouse {
            let _ = execute!(out, MouseReports(false));
        }
        if fullscreen {
            let _ = execute!(out, terminal::LeaveAlternateScreen);
        }
        let _ = execute!(out, cursor::Show);
        let _ = terminal::disable_raw_mode();
        let _ = out.flush();
    }
}

impl Drop for Restore {
    fn drop(&mut self) {
        Restore::undo(self.fullscreen, self.mouse);
        let _ = std::panic::take_hook();
    }
}

/// While the picker runs, standard output goes to the terminal even when the shell captures
/// it, as in dir=$(acd): the terminal's answers to the picker's queries come back there.
struct TtyStdout {
    #[cfg(unix)]
    saved: Option<i32>,
}

impl TtyStdout {
    fn take() -> io::Result<TtyStdout> {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            if io::stdout().is_terminal() {
                return Ok(TtyStdout { saved: None });
            }
            let tty = std::fs::OpenOptions::new().read(true).write(true).open("/dev/tty")?;
            io::stdout().flush()?;
            let saved = unsafe { libc::dup(1) };
            if saved < 0 || unsafe { libc::dup2(tty.as_raw_fd(), 1) } < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(TtyStdout { saved: Some(saved) })
        }
        #[cfg(not(unix))]
        {
            if io::stdout().is_terminal() {
                Ok(TtyStdout {})
            } else {
                Err(io::Error::other("standard output is not a terminal"))
            }
        }
    }
}

impl Drop for TtyStdout {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(saved) = self.saved {
            let _ = io::stdout().flush();
            unsafe {
                libc::dup2(saved, 1);
                libc::close(saved);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heights() {
        assert_eq!("80%".parse(), Ok(Height::Percent(80)));
        assert_eq!("20".parse(), Ok(Height::Sessions(20)));
        assert!("0%".parse::<Height>().is_err());
        assert!("101%".parse::<Height>().is_err());
        assert!("0".parse::<Height>().is_err());
        assert_eq!(Height::Percent(80).lines(50, 1000), 40);
        assert_eq!(Height::Percent(80).lines(50, 5), 7);
        assert_eq!(Height::Sessions(20).lines(50, 1000), 22);
        assert_eq!(Height::Sessions(20).lines(10, 1000), 10);
        assert_eq!(Height::Sessions(20).lines(50, 0), 3);
    }

    #[test]
    fn fitting() {
        assert_eq!(fit_right("hello", 10), "hello");
        assert_eq!(fit_right("hello world", 6), "hello…");
        assert_eq!(fit_left("~/src/project/deep", 8), "…ct/deep");
        assert_eq!(fit_left_shift("abcdef", 4), ("…def".to_string(), 2));
        assert_eq!(fit_left("abc", 0), "");
    }

    #[test]
    fn finds_occurrences() {
        assert_eq!(
            occurrences("A Webhook and webhooks", "webhook"),
            vec![2, 3, 4, 5, 6, 7, 8, 14, 15, 16, 17, 18, 19, 20]
        );
        assert_eq!(occurrences("née webhook", "webhook"), vec![4, 5, 6, 7, 8, 9, 10]);
        assert!(occurrences("nothing", "webhook").is_empty());
    }

    #[test]
    fn places_the_cursor() {
        let input: Vec<char> = "a日b".chars().collect();
        assert_eq!(cursor_at(&input, 0), 0);
        assert_eq!(cursor_at(&input, 1), 1);
        assert_eq!(cursor_at(&input, 2), 1);
        assert_eq!(cursor_at(&input, 3), 2);
        assert_eq!(cursor_at(&input, 40), 3);
    }

    #[test]
    fn takes_the_mouse() {
        use ratatui::backend::TestBackend;
        let sessions: Vec<Session> = (0..30)
            .map(|n| Session::new(Agent::Codex, format!("s{n}"), Timestamp::UNIX_EPOCH, "/nowhere".into()))
            .collect();
        let options = Options {
            action: Action::Id,
            deep: false,
            limit: None,
            height: Height::default(),
            icons: Icons::None,
            status: false,
            preview: false,
            mouse: true,
        };
        let mut picker = Picker::new(&sessions, "", &options);
        let mut term = Terminal::new(TestBackend::new(80, 12)).unwrap();
        let mut draw = |picker: &mut Picker| {
            term.draw(|f| picker.draw(f)).unwrap();
        };
        let mouse = |kind, column, row| MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE };
        let (down, up) = (MouseEventKind::Down(MouseButton::Left), MouseEventKind::Up(MouseButton::Left));
        draw(&mut picker);

        // The list is on rows 1 to 10, below the prompt.
        picker.mouse(mouse(MouseEventKind::ScrollDown, 5, 3));
        assert_eq!(picker.selected, 1);
        picker.mouse(mouse(MouseEventKind::ScrollUp, 5, 3));
        picker.mouse(mouse(MouseEventKind::ScrollUp, 5, 3));
        assert_eq!(picker.selected, 0);

        assert!(picker.mouse(mouse(down, 5, 4)).is_none());
        assert!(picker.mouse(mouse(up, 5, 4)).is_none());
        assert_eq!(picker.selected, 3);
        picker.mouse(mouse(down, 5, 4));
        assert!(matches!(picker.mouse(mouse(up, 5, 4)), Some(Outcome::Chosen(3, Action::Id))));

        // Clicks on different sessions make no double click.
        picker.mouse(mouse(down, 5, 2));
        picker.mouse(mouse(up, 5, 2));
        picker.mouse(mouse(down, 5, 3));
        assert!(picker.mouse(mouse(up, 5, 3)).is_none());
        assert_eq!(picker.selected, 2);

        for _ in 0..13 {
            picker.mouse(mouse(MouseEventKind::ScrollDown, 5, 3));
        }
        draw(&mut picker);
        assert_eq!(picker.offset, 6);
        picker.mouse(mouse(down, 5, 1));
        assert_eq!(picker.selected, 6);

        picker.input = "héllo".chars().collect();
        draw(&mut picker);
        picker.mouse(mouse(down, 5, 0));
        assert_eq!(picker.cursor, 3);
        picker.mouse(mouse(down, 0, 0));
        assert_eq!(picker.cursor, 0);

        // With the preview beside the list, the wheel scrolls it there.
        picker.toggle_preview();
        draw(&mut picker);
        picker.mouse(mouse(MouseEventKind::ScrollDown, 60, 5));
        assert_eq!((picker.selected, picker.preview.scroll), (6, 3));
        picker.mouse(mouse(MouseEventKind::ScrollDown, 5, 5));
        assert_eq!(picker.selected, 7);
    }

    #[test]
    fn keeps_the_footer_at_the_bottom() {
        use ratatui::backend::TestBackend;
        let sessions: Vec<Session> = (0..30)
            .map(|n| {
                let session = Session::new(Agent::Codex, format!("s{n}"), Timestamp::UNIX_EPOCH, "/nowhere".into());
                session.title(&format!("task {n}"))
            })
            .collect();
        let options = Options {
            action: Action::Id,
            deep: false,
            limit: None,
            height: Height::default(),
            icons: Icons::None,
            status: false,
            preview: false,
            mouse: false,
        };
        let mut picker = Picker::new(&sessions, "task 17", &options);
        assert_eq!(picker.visible, vec![17]);
        let mut term = Terminal::new(TestBackend::new(80, 12)).unwrap();
        term.draw(|f| picker.draw(f)).unwrap();
        let buffer = term.backend().buffer();
        let row = |y| (0..80).map(|x| buffer[(x, y)].symbol()).collect::<String>();
        assert!(row(1).contains("task 17"));
        assert!(row(2).trim().is_empty());
        assert!(row(11).starts_with(" files  state  cwd  memory  resume  read  id  s17"));
    }

    #[test]
    fn leaves_room_for_the_directory() {
        use ratatui::backend::TestBackend;
        let mut session = Session::new(Agent::Claude, "s".to_string(), Timestamp::UNIX_EPOCH, "/nowhere".into());
        session.files = Some("/nowhere/s/123456789012/scratchpad".into());
        session.running = Some(Running::Waiting);
        let sessions = [session];
        let options = Options {
            action: Action::Go(Dest::Files),
            deep: false,
            limit: None,
            height: Height::default(),
            icons: Icons::None,
            status: true,
            preview: false,
            mouse: false,
        };
        for (width, words) in [(100, "waiting for you"), (120, "Claude Code is waiting for you")] {
            let mut picker = Picker::new(&sessions, "", &options);
            let mut term = Terminal::new(TestBackend::new(width, 5)).unwrap();
            term.draw(|f| picker.draw(f)).unwrap();
            let buffer = term.backend().buffer();
            let footer = (0..width).map(|x| buffer[(x, 4)].symbol()).collect::<String>();
            assert!(footer.contains("scratchpad  (made when chosen)") && footer.contains(words), "{footer}");
        }
    }

    #[test]
    fn stays_without_memory() {
        use ratatui::backend::TestBackend;
        let session = |agent| Session::new(agent, "s".to_string(), Timestamp::UNIX_EPOCH, "/nowhere".into());
        let mut kept = session(Agent::Claude);
        kept.memory = Some(std::env::temp_dir());
        let sessions = [session(Agent::Codex), session(Agent::Crush), kept];
        let options = Options {
            action: Action::Go(Dest::Memory),
            deep: false,
            limit: None,
            height: Height::default(),
            icons: Icons::None,
            status: false,
            preview: false,
            mouse: false,
        };
        let mut picker = Picker::new(&sessions, "", &options);
        let mut term = Terminal::new(TestBackend::new(80, 6)).unwrap();
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        for (n, said) in ["no memory saved", "keeps no memory"].into_iter().enumerate() {
            picker.selected = n;
            term.draw(|f| picker.draw(f)).unwrap();
            let buffer = term.backend().buffer();
            assert!((0..80).map(|x| buffer[(x, 5)].symbol()).collect::<String>().contains(said));
            assert!(picker.key(enter).is_none());
        }
        picker.selected = 2;
        assert!(matches!(picker.key(enter), Some(Outcome::Chosen(2, Action::Go(Dest::Memory)))));
    }

    #[test]
    fn lights_the_key_pressed() {
        use ratatui::backend::TestBackend;
        let sessions = [Session::new(Agent::Codex, "s".to_string(), Timestamp::UNIX_EPOCH, "/nowhere".into())];
        let options = Options {
            action: Action::Id,
            deep: false,
            limit: None,
            height: Height::default(),
            icons: Icons::None,
            status: false,
            preview: false,
            mouse: false,
        };
        let mut picker = Picker::new(&sessions, "", &options);
        let mut term = Terminal::new(TestBackend::new(100, 5)).unwrap();
        let mut lit = |picker: &mut Picker| {
            term.draw(|f| picker.draw(f)).unwrap();
            let buffer = term.backend().buffer();
            (0..100).filter(|&x| buffer[(x, 0)].bg == Color::Cyan).map(|x| buffer[(x, 0)].symbol()).collect::<String>()
        };
        assert_eq!(lit(&mut picker), "");
        picker.key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(lit(&mut picker), " tab: action ");
        picker.key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::CONTROL));
        assert_eq!(lit(&mut picker), " ^/: preview ");
        picker.pressed = Some(("^/", Instant::now() - LIT));
        assert_eq!(lit(&mut picker), "");
        assert_eq!(picker.pressed, None);
    }

    #[test]
    fn highlights() {
        let plain = Style::new();
        let hl = Style::new().add_modifier(Modifier::BOLD);
        let spans = highlight("abcd", &[1, 2], plain, hl);
        let parts: Vec<(&str, bool)> = spans.iter().map(|s| (s.content.as_ref(), s.style == hl)).collect();
        assert_eq!(parts, vec![("a", false), ("bc", true), ("d", false)]);
    }
}
