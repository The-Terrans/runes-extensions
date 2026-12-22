//! Input autocomplete for `/` slash commands and `@file` paths.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use runes_protocol::provider::ThinkingLevel;
use runes_protocol::ui::CommandInfo;

const CACHE_TTL: Duration = Duration::from_secs(5);
const MAX_DEPTH: usize = 6;
const MAX_INDEX: usize = 2_000;
const MAX_RESULTS: usize = 50;

const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "__pycache__",
    ".venv",
    "venv",
    ".next",
    ".cache",
    "dist",
    "build",
];

const TUI_COMMANDS: &[(&str, Option<&str>, &str)] = &[
    ("help", None, "Show commands and keys"),
    ("tools", None, "List available tools"),
    ("config", None, "Toggle UI settings (show thinking, etc.)"),
];

const FALLBACK_ENGINE_COMMANDS: &[(&str, Option<&str>, &str)] = &[
    (
        "info",
        None,
        "Show session details, messages, tools and token usage",
    ),
    ("sessions", None, "Browse and switch saved sessions"),
    ("new", None, "Start a new session"),
    ("rename", Some("<name>"), "Rename the current session"),
    ("delete", Some("[id]"), "Delete a saved session"),
    ("clear", None, "Drop the conversation and start over"),
    (
        "compact",
        Some("[focus]"),
        "Summarise the older conversation now",
    ),
    (
        "thinking",
        Some("[level]"),
        "Set thinking level (default, off, low, medium, high)",
    ),
    ("quit", None, "Stop the turn, write the log, and exit"),
];

fn thinking_desc(level: ThinkingLevel) -> &'static str {
    match level {
        ThinkingLevel::Default => "Use provider default",
        ThinkingLevel::Off => "Disable thinking",
        ThinkingLevel::Minimal => "Minimal reasoning",
        ThinkingLevel::Low => "Light reasoning",
        ThinkingLevel::Medium => "Balanced reasoning",
        ThinkingLevel::High => "Deep reasoning",
        ThinkingLevel::Xhigh => "Extra high reasoning",
        ThinkingLevel::Max => "Maximum reasoning",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Command,
    File,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Text shown on the left of the popup row.
    pub label: String,
    /// Dim secondary text shown on the right (description / extension source).
    pub detail: String,
    /// Text inserted in place of `start..end` (without trailing space).
    pub insert: String,
    /// Add a space after `insert` when accepting (unless already followed by whitespace).
    pub trailing_space: bool,
    /// Keep the popup open after accepting (e.g. descending into a directory).
    pub keep_open: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Popup {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
    pub items: Vec<Item>,
    pub selected: usize,
}

impl Popup {
    pub fn current(&self) -> Option<&Item> {
        self.items.get(self.selected)
    }

    pub fn up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    pub fn down(&mut self) {
        self.selected = (self.selected + 1).min(self.items.len().saturating_sub(1));
    }
}

struct Entry {
    path: String,
    is_dir: bool,
}

#[derive(Default)]
pub struct FileCache {
    cwd: Option<PathBuf>,
    entries: Vec<Entry>,
    loaded: Option<Instant>,
}

impl FileCache {
    fn entries(&mut self, cwd: &Path) -> &[Entry] {
        let fresh = self.cwd.as_deref() == Some(cwd)
            && self.loaded.is_some_and(|t| t.elapsed() < CACHE_TTL);
        if !fresh {
            self.entries = scan_dir(cwd);
            self.cwd = Some(cwd.to_path_buf());
            self.loaded = Some(Instant::now());
        }
        &self.entries
    }
}

enum Trigger<'a> {
    Command {
        start: usize,
        end: usize,
        query: &'a str,
    },
    ThinkingArg {
        start: usize,
        end: usize,
        query: &'a str,
    },
    File {
        start: usize,
        end: usize,
        query: &'a str,
    },
}

/// Compute the active autocomplete popup for `(text, cursor)`, if any.
pub fn compute(
    text: &str,
    cursor: usize,
    commands: &[CommandInfo],
    thinking_levels: &[ThinkingLevel],
    cwd: Option<&Path>,
    cache: &mut FileCache,
) -> Option<Popup> {
    let cursor = cursor.min(text.len());
    match detect(text, cursor)? {
        Trigger::Command { start, end, query } => {
            let items = complete_commands(query, commands);
            if items.is_empty() {
                return None;
            }
            Some(Popup {
                kind: Kind::Command,
                start,
                end,
                items,
                selected: 0,
            })
        }
        Trigger::ThinkingArg { start, end, query } => {
            let items = complete_thinking(query, thinking_levels);
            if items.is_empty() {
                return None;
            }
            Some(Popup {
                kind: Kind::Command,
                start,
                end,
                items,
                selected: 0,
            })
        }
        Trigger::File { start, end, query } => {
            let cwd = cwd?;
            let items = complete_files(query, cache.entries(cwd));
            if items.is_empty() {
                return None;
            }
            Some(Popup {
                kind: Kind::File,
                start,
                end,
                items,
                selected: 0,
            })
        }
    }
}

fn detect(text: &str, cursor: usize) -> Option<Trigger<'_>> {
    if let Some(cmd) = detect_command(text, cursor) {
        return Some(cmd);
    }
    if let Some(arg) = detect_thinking_arg(text, cursor) {
        return Some(arg);
    }
    detect_file(text, cursor)
}

fn detect_thinking_arg(text: &str, cursor: usize) -> Option<Trigger<'_>> {
    let before = &text[..cursor];
    if before.contains('\n') {
        return None;
    }
    let trimmed = before.trim_start();
    let rest = trimmed.strip_prefix("/thinking")?;
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let after_cmd = rest.trim_start();
    if after_cmd.chars().any(char::is_whitespace) {
        return None;
    }
    let start = cursor - after_cmd.len();
    let end = token_end(text, cursor);
    Some(Trigger::ThinkingArg {
        start,
        end,
        query: after_cmd,
    })
}

fn detect_command(text: &str, cursor: usize) -> Option<Trigger<'_>> {
    let before = &text[..cursor];
    if before.contains('\n') {
        return None;
    }
    let start = before.len() - before.trim_start().len();
    let token = &before[start..];
    let query = token.strip_prefix('/')?;
    if query.chars().any(|c| c.is_whitespace() || c == '/') {
        return None;
    }
    let end = token_end(text, cursor);
    Some(Trigger::Command { start, end, query })
}

fn detect_file(text: &str, cursor: usize) -> Option<Trigger<'_>> {
    let before = &text[..cursor];
    let start = before
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    let token = &before[start..];
    let query = token.strip_prefix('@')?;
    let end = token_end(text, cursor);
    Some(Trigger::File { start, end, query })
}

fn token_end(text: &str, cursor: usize) -> usize {
    text[cursor..]
        .char_indices()
        .find(|(_, c)| c.is_whitespace())
        .map(|(i, _)| cursor + i)
        .unwrap_or(text.len())
}

fn complete_commands(query: &str, commands: &[CommandInfo]) -> Vec<Item> {
    let mut seen = HashSet::new();
    let mut all = Vec::new();

    for &(name, args, desc) in TUI_COMMANDS {
        if seen.insert(name.to_string()) {
            all.push(command_item(name, args, desc, "tui"));
        }
    }
    for c in commands {
        if seen.insert(c.name.clone()) {
            all.push(command_item(
                &c.name,
                c.args.as_deref(),
                &c.description,
                &c.from,
            ));
        }
    }
    for &(name, args, desc) in FALLBACK_ENGINE_COMMANDS {
        if seen.insert(name.to_string()) {
            all.push(command_item(name, args, desc, "runes"));
        }
    }

    if query.is_empty() {
        return all;
    }

    let needle = query.to_ascii_lowercase();
    let mut ranked: Vec<(u8, usize, Item)> = all
        .into_iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let name = item.insert.trim_start_matches('/').to_ascii_lowercase();
            let score = if name.starts_with(&needle) {
                0
            } else if name.contains(&needle) {
                1
            } else {
                return None;
            };
            Some((score, idx, item))
        })
        .collect();
    ranked.sort_by_key(|(score, idx, _)| (*score, *idx));
    ranked.into_iter().map(|(_, _, item)| item).collect()
}

fn command_item(name: &str, args: Option<&str>, desc: &str, from: &str) -> Item {
    let label = match args {
        Some(a) if !a.is_empty() => format!("/{name} {a}"),
        _ => format!("/{name}"),
    };
    let detail = if from == "tui" || from == "runes" {
        desc.to_string()
    } else if desc.is_empty() {
        format!("({from})")
    } else {
        format!("{desc} ({from})")
    };
    Item {
        label,
        detail,
        insert: format!("/{name}"),
        trailing_space: args.is_some_and(|a| !a.is_empty()) || (from != "tui" && from != "runes"),
        keep_open: name == "thinking",
    }
}

fn complete_thinking(query: &str, levels: &[ThinkingLevel]) -> Vec<Item> {
    let available = if levels.is_empty() {
        &ThinkingLevel::STANDARD[..]
    } else {
        levels
    };
    let all: Vec<Item> = available
        .iter()
        .map(|&level| {
            let name = level.as_str();
            Item {
                label: name.to_string(),
                detail: thinking_desc(level).to_string(),
                insert: name.to_string(),
                trailing_space: false,
                keep_open: false,
            }
        })
        .collect();
    if query.is_empty() {
        return all;
    }
    let needle = query.to_ascii_lowercase();
    let mut ranked: Vec<(u8, usize, Item)> = all
        .into_iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let score = if item.label.starts_with(&needle) {
                0
            } else if item.label.contains(&needle) {
                1
            } else {
                return None;
            };
            Some((score, idx, item))
        })
        .collect();
    ranked.sort_by_key(|(score, idx, _)| (*score, *idx));
    ranked.into_iter().map(|(_, _, item)| item).collect()
}

fn complete_files(query: &str, entries: &[Entry]) -> Vec<Item> {
    let query = query.strip_prefix("./").unwrap_or(query);
    let show_hidden = query.starts_with('.') || query.contains("/.");
    let needle = query.to_ascii_lowercase();

    let mut ranked: Vec<(u8, usize, &Entry)> = entries
        .iter()
        .filter(|e| show_hidden || !is_hidden(&e.path))
        .filter_map(|e| {
            let score = file_score(&e.path, &needle)?;
            Some((score, e.path.len(), e))
        })
        .collect();

    ranked.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.path.cmp(&b.2.path)));
    ranked
        .into_iter()
        .take(MAX_RESULTS)
        .map(|(_, _, e)| Item {
            label: e.path.clone(),
            detail: String::new(),
            insert: format!("@{}", e.path),
            trailing_space: !e.is_dir,
            keep_open: e.is_dir,
        })
        .collect()
}

fn file_score(path: &str, needle: &str) -> Option<u8> {
    if needle.is_empty() {
        return Some(0);
    }
    let lower = path.to_ascii_lowercase();
    if lower.starts_with(needle) {
        return Some(0);
    }
    let trimmed = lower.trim_end_matches('/');
    let base = trimmed.rsplit('/').next().unwrap_or(trimmed);
    if base.starts_with(needle) {
        return Some(1);
    }
    if lower.contains(needle) {
        return Some(2);
    }
    if needle.len() >= 2 && is_subsequence(&lower, needle) {
        return Some(3);
    }
    None
}

fn is_subsequence(haystack: &str, needle: &str) -> bool {
    let mut chars = needle.chars();
    let Some(mut want) = chars.next() else {
        return true;
    };
    for c in haystack.chars() {
        if c == want {
            match chars.next() {
                Some(next) => want = next,
                None => return true,
            }
        }
    }
    false
}

fn is_hidden(path: &str) -> bool {
    path.trim_end_matches('/')
        .split('/')
        .any(|seg| seg.starts_with('.'))
}

fn scan_dir(root: &Path) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut queue = VecDeque::new();
    queue.push_back((root.to_path_buf(), String::new(), 0usize));

    while let Some((dir, prefix, depth)) = queue.pop_front() {
        if out.len() >= MAX_INDEX || depth >= MAX_DEPTH {
            continue;
        }
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<_> = read.flatten().collect();
        children.sort_by_key(|e| e.file_name());

        for child in children {
            if out.len() >= MAX_INDEX {
                break;
            }
            let Ok(ft) = child.file_type() else {
                continue;
            };
            if ft.is_symlink() {
                continue;
            }
            let name = child.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let is_dir = ft.is_dir();
            if is_dir && SKIP_DIRS.contains(&name) {
                continue;
            }
            let rel = if prefix.is_empty() {
                name.to_string()
            } else {
                format!("{prefix}/{name}")
            };
            if is_dir {
                out.push(Entry {
                    path: format!("{rel}/"),
                    is_dir: true,
                });
                queue.push_back((child.path(), rel, depth + 1));
            } else {
                out.push(Entry {
                    path: rel,
                    is_dir: false,
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(name: &str, args: Option<&str>, desc: &str, from: &str) -> CommandInfo {
        CommandInfo {
            name: name.into(),
            description: desc.into(),
            from: from.into(),
            args: args.map(String::from),
        }
    }

    #[test]
    fn slash_commands_rank_prefix_before_substring_and_skip_paths() {
        let cmds = vec![
            cmd("clear", None, "Clear", "runes"),
            cmd("login", Some("[provider]"), "Sign in", "runes"),
            cmd("model", Some("[provider/model]"), "Switch model", "runes"),
            cmd("deploy", None, "Deploy app", "ops"),
        ];
        let mut cache = FileCache::default();

        let p = compute("/mo", 3, &cmds, &[], None, &mut cache).unwrap();
        assert_eq!(p.kind, Kind::Command);
        assert_eq!(p.items[0].insert, "/model");
        assert!(p.items[0].trailing_space);

        // Substring match works too (`el` matches `help` and `model`).
        let p = compute("/el", 3, &cmds, &[], None, &mut cache).unwrap();
        let names: Vec<_> = p.items.iter().map(|i| i.insert.as_str()).collect();
        assert!(names.contains(&"/help") && names.contains(&"/model"));

        // Paths and args after space do not trigger command completion.
        assert!(compute("/tmp/x", 6, &cmds, &[], None, &mut cache).is_none());
        assert!(compute("/model ", 7, &cmds, &[], None, &mut cache).is_none());
        assert!(compute("hello /help", 11, &cmds, &[], None, &mut cache).is_none());

        // `/thinking ` triggers thinking level suggestions filtered to the active model's levels.
        let p = compute("/thinking ", 10, &cmds, &[], None, &mut cache).unwrap();
        let levels: Vec<_> = p.items.iter().map(|i| i.insert.as_str()).collect();
        assert_eq!(levels, ["default", "off", "low", "medium", "high"]);

        let deepseek = [
            ThinkingLevel::Default,
            ThinkingLevel::Off,
            ThinkingLevel::Low,
            ThinkingLevel::High,
            ThinkingLevel::Max,
        ];
        let p = compute("/thinking ", 10, &cmds, &deepseek, None, &mut cache).unwrap();
        let levels: Vec<_> = p.items.iter().map(|i| i.insert.as_str()).collect();
        assert_eq!(levels, ["default", "off", "low", "high", "max"]);

        let p = compute("/thinking h", 11, &cmds, &deepseek, None, &mut cache).unwrap();
        assert_eq!(p.items.len(), 1);
        assert_eq!(p.items[0].insert, "high");

        // Session commands are available in autocomplete (and `/rename` adds a trailing space).
        let p = compute("/ren", 4, &[], &[], None, &mut cache).unwrap();
        assert_eq!(p.items[0].insert, "/rename");
        assert!(p.items[0].trailing_space);

        let p = compute("/ses", 4, &[], &[], None, &mut cache).unwrap();
        let names: Vec<_> = p.items.iter().map(|i| i.insert.as_str()).collect();
        assert_eq!(names, ["/sessions"]);
        let p = compute("/inf", 4, &[], &[], None, &mut cache).unwrap();
        assert_eq!(p.items[0].insert, "/info");
    }

    #[test]
    fn file_completion_ignores_emails_skips_hidden_until_dot_and_marks_dirs() {
        let dir = std::env::temp_dir().join(format!("runes-complete-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/tui")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "").unwrap();
        std::fs::write(dir.join(".env"), "").unwrap();
        std::fs::write(dir.join(".git/HEAD"), "").unwrap();
        std::fs::write(dir.join("src/main.rs"), "").unwrap();
        std::fs::write(dir.join("src/tui/app.rs"), "").unwrap();

        let mut cache = FileCache::default();

        // Emails don't trigger `@` completion.
        assert!(compute("user@src", 8, &[], &[], Some(&dir), &mut cache).is_none());

        // Bare `@` hides dotfiles and skips `.git`.
        let p = compute("check @", 7, &[], &[], Some(&dir), &mut cache).unwrap();
        assert_eq!(p.kind, Kind::File);
        let labels: Vec<_> = p.items.iter().map(|i| i.label.as_str()).collect();
        assert!(labels.contains(&"Cargo.toml"));
        assert!(labels.contains(&"src/"));
        assert!(!labels.contains(&".env"));
        assert!(!labels.iter().any(|l| l.starts_with(".git")));

        // Typing `@.` reveals dotfiles first (still excluding `.git`).
        let p = compute("@.", 2, &[], &[], Some(&dir), &mut cache).unwrap();
        assert_eq!(p.items[0].label, ".env");
        assert!(!p.items.iter().any(|i| i.label.starts_with(".git")));

        // Basename match finds nested files (`@app` -> `src/tui/app.rs`).
        let p = compute("fix @app", 8, &[], &[], Some(&dir), &mut cache).unwrap();
        assert_eq!(p.items[0].insert, "@src/tui/app.rs");
        assert!(p.items[0].trailing_space);
        assert!(!p.items[0].keep_open);

        // Directories keep the popup open and omit trailing space.
        let p = compute("@src", 4, &[], &[], Some(&dir), &mut cache).unwrap();
        let src = p.items.iter().find(|i| i.label == "src/").unwrap();
        assert_eq!(src.insert, "@src/");
        assert!(!src.trailing_space);
        assert!(src.keep_open);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
