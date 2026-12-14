//! Which sessions to show: by time, by directory, and by fuzzy match against what is typed.

use std::path::{Path, PathBuf};

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::session::Session;
use crate::util;
use crate::when::Range;

pub struct Filter {
    pub range: Range,
    /// The directory, as given and with symlinks resolved, that sessions must have run in or below.
    pub project: Option<(PathBuf, PathBuf)>,
}

impl Filter {
    /// A directory may be gone and still have sessions that ran in it.
    pub fn project(dir: &Path) -> Result<(PathBuf, PathBuf), String> {
        // ~ as typed in quotes, which the shell leaves alone.
        let dir = match dir.strip_prefix("~") {
            Ok(rest) => util::home().join(rest),
            Err(_) => dir.to_path_buf(),
        };
        let dir = dir.as_path();
        let abs = std::path::absolute(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let real = abs.canonicalize().unwrap_or_else(|_| abs.clone());
        Ok((abs, real))
    }

    pub fn keep(&self, s: &Session) -> bool {
        self.range.overlaps(s.created, s.updated)
            && self.project.as_ref().is_none_or(|(abs, real)| {
                s.cwd.as_deref().is_some_and(|cwd| cwd.starts_with(abs) || cwd.starts_with(real))
            })
    }
}

/// The text of a session that typing matches: the parts shown in the picker, then the ID.
pub struct Haystack {
    pub agent: String,
    pub place: String,
    pub title: String,
    pub text: String,
    /// Where place, title and the ID start in `text`, in characters.
    starts: [u32; 3],
}

impl Haystack {
    pub fn new(s: &Session) -> Haystack {
        let agent = s.agent.name().to_string();
        let place = s.cwd.as_deref().map(util::tilde).unwrap_or_default();
        let title = if s.title.is_empty() { "(untitled)".to_string() } else { s.title.clone() };
        let mut starts = [0; 3];
        let mut text = String::new();
        for (i, part) in [&agent, &place, &title, &s.id].into_iter().enumerate() {
            if i > 0 {
                text.push(' ');
                starts[i - 1] = text.chars().count() as u32;
            }
            text.push_str(part);
        }
        // The directory in full too, when it is shown with ~.
        if let Some(cwd) = s.cwd.as_deref().and_then(|c| c.to_str())
            && cwd != place
        {
            text.push(' ');
            text.push_str(cwd);
        }
        Haystack { agent, place, title, text, starts }
    }

    /// Which characters of agent, place and title a match covers.
    pub fn split(&self, indices: &[u32]) -> [Vec<u32>; 3] {
        let [p, t, id] = self.starts;
        let mut out = [Vec::new(), Vec::new(), Vec::new()];
        for &i in indices {
            match i {
                i if i < p => out[0].push(i),
                i if i >= p && i < t => out[1].push(i - p),
                i if i >= t && i < id => out[2].push(i - t),
                _ => {}
            }
        }
        out
    }
}

pub struct Query {
    pattern: Pattern,
    matcher: Matcher,
    buf: Vec<char>,
    fuzzy: bool,
}

impl Query {
    /// A query that matches as fzf does: each word fuzzily, unless it has one of fzf's marks.
    pub fn fuzzy(text: &str) -> Query {
        Query::new(text, true)
    }

    /// A query in which each word must appear as it is, unless it has one of fzf's marks: for
    /// choosing without asking, where a loose match would go somewhere unexpected.
    pub fn exact(text: &str) -> Query {
        Query::new(text, false)
    }

    fn new(text: &str, fuzzy: bool) -> Query {
        let mut q = Query {
            pattern: Pattern::default(),
            matcher: Matcher::new(Config::DEFAULT.match_paths()),
            buf: Vec::new(),
            fuzzy,
        };
        q.set(text);
        q
    }

    pub fn set(&mut self, text: &str) {
        let text = if self.fuzzy {
            text.to_string()
        } else {
            let exact = |w: &str| {
                if w.starts_with(['\'', '^', '!']) || w.ends_with('$') { w.to_string() } else { format!("'{w}") }
            };
            text.split_whitespace().map(exact).collect::<Vec<_>>().join(" ")
        };
        self.pattern = Pattern::parse(&text, CaseMatching::Smart, Normalization::Smart);
    }

    pub fn is_empty(&self) -> bool {
        self.pattern.atoms.is_empty()
    }

    /// How well a session matches, higher being better, or None if it doesn't.
    pub fn score(&mut self, h: &Haystack) -> Option<u32> {
        if self.is_empty() {
            return Some(0);
        }
        self.pattern.score(Utf32Str::new(&h.text, &mut self.buf), &mut self.matcher)
    }

    pub fn matches(&mut self, h: &Haystack) -> bool {
        self.score(h).is_some()
    }

    /// The characters that words of the query match, even when other words don't match: in
    /// searching messages, a word can match what was said instead.
    pub fn indices(&mut self, h: &Haystack) -> Vec<u32> {
        let mut indices = Vec::new();
        let text = Utf32Str::new(&h.text, &mut self.buf);
        for atom in self.pattern.atoms.iter().filter(|a| !a.negative) {
            let before = indices.len();
            if atom.indices(text, &mut self.matcher, &mut indices).is_none() {
                indices.truncate(before);
            }
        }
        indices.sort_unstable();
        indices.dedup();
        indices
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Agent;
    use jiff::Timestamp;

    fn session(title: &str, cwd: &str) -> Session {
        let mut s =
            Session::new(Agent::Claude, "c9358548-a3cb-4033-852a-5d2732d0ad3d", Timestamp::UNIX_EPOCH, "/s".into())
                .title(title);
        s.cwd = Some(cwd.into());
        s
    }

    #[test]
    fn matching() {
        let s = session("Rust acd CLI", "/work/acd");
        let h = Haystack::new(&s);
        let mut q = Query::fuzzy("rust cli");
        assert!(q.matches(&h));
        q.set("rcli");
        assert!(q.matches(&h));
        q.set("claude c935854");
        assert!(q.matches(&h));
        q.set("codex");
        assert!(!q.matches(&h));
        q.set("!rust");
        assert!(!q.matches(&h));
        q.set("");
        assert!(q.matches(&h));

        let mut exact = Query::exact("rcli");
        assert!(!exact.matches(&h));
        exact.set("RUST cli");
        assert!(!exact.matches(&h));
        exact.set("rust cli");
        assert!(exact.matches(&h));
        exact.set("^claude !codex absent");
        assert!(!exact.matches(&h));
        exact.set("^claude !codex CLI");
        assert!(exact.matches(&h));
    }

    #[test]
    fn splits_highlights() {
        let s = session("Rust", "/w");
        let h = Haystack::new(&s);
        assert_eq!(h.text, "claude /w Rust c9358548-a3cb-4033-852a-5d2732d0ad3d");
        let mut q = Query::fuzzy("'Rust");
        let [agent, place, title] = h.split(&q.indices(&h));
        assert!(agent.is_empty() && place.is_empty());
        assert_eq!(title, vec![0, 1, 2, 3]);
    }

    #[test]
    fn projects() {
        let dir = std::env::temp_dir();
        let (abs, real) = Filter::project(&dir).unwrap();
        let f = Filter { range: Range::default(), project: Some((abs.clone(), real.clone())) };
        assert!(f.keep(&session("x", real.join("sub").to_str().unwrap())));
        assert!(f.keep(&session("x", abs.to_str().unwrap())));
        assert!(!f.keep(&session("x", "/elsewhere")));
        let mut no_cwd = session("x", "/");
        no_cwd.cwd = None;
        assert!(!f.keep(&no_cwd));
    }
}
