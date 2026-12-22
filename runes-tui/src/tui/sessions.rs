//! Searchable session browser and delete-confirmation state.

pub use runes_protocol::ui::SessionSummary;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserMode {
    Browse,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Project,
    All,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmDelete {
    pub session: SessionSummary,
    /// When `true`, cancelling returns to the session list; otherwise closes the panel.
    pub return_to_browser: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionBrowser {
    pub mode: BrowserMode,
    pub scope: Scope,
    pub items: Vec<SessionSummary>,
    pub filter: String,
    pub selected: usize,
    pub confirm: Option<ConfirmDelete>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DeleteOpen {
    Browser(SessionBrowser),
    RefusedCurrent,
    NotFound,
}

impl SessionBrowser {
    pub fn new(mode: BrowserMode, items: Vec<SessionSummary>, current_cwd: Option<&str>) -> Self {
        let scope = if has_cwd(current_cwd) {
            Scope::Project
        } else {
            Scope::All
        };
        Self {
            mode,
            scope,
            items,
            filter: String::new(),
            selected: 0,
            confirm: None,
        }
    }

    pub fn with_filter(mut self, filter: String) -> Self {
        self.filter = filter;
        self.selected = 0;
        self
    }

    /// Resolve `/delete <arg>` against the list returned by `sessions/list`.
    /// Exact ID match opens confirmation directly (unless it is the active session);
    /// otherwise a non-empty substring match opens delete mode pre-filtered.
    pub fn for_delete_target(
        items: Vec<SessionSummary>,
        target: &str,
        current_id: Option<&str>,
    ) -> DeleteOpen {
        if let Some(exact) = items.iter().find(|s| s.id == target).cloned() {
            if current_id == Some(exact.id.as_str()) {
                return DeleteOpen::RefusedCurrent;
            }
            return DeleteOpen::Browser(Self {
                mode: BrowserMode::Delete,
                scope: Scope::All,
                items,
                filter: String::new(),
                selected: 0,
                confirm: Some(ConfirmDelete {
                    session: exact,
                    return_to_browser: false,
                }),
            });
        }
        let browser = Self {
            mode: BrowserMode::Delete,
            scope: Scope::All,
            items,
            filter: target.to_string(),
            selected: 0,
            confirm: None,
        };
        if browser.filtered_items(None).is_empty() {
            DeleteOpen::NotFound
        } else {
            DeleteOpen::Browser(browser)
        }
    }

    pub fn scoped_items<'a>(&'a self, current_cwd: Option<&str>) -> Vec<&'a SessionSummary> {
        match (self.scope, current_cwd) {
            (Scope::Project, Some(cwd)) if !cwd.is_empty() => {
                self.items.iter().filter(|s| s.cwd == cwd).collect()
            }
            _ => self.items.iter().collect(),
        }
    }

    pub fn filtered_items<'a>(&'a self, current_cwd: Option<&str>) -> Vec<&'a SessionSummary> {
        let scoped = self.scoped_items(current_cwd);
        if self.filter.is_empty() {
            return scoped;
        }
        let needle = self.filter.to_ascii_lowercase();
        scoped
            .into_iter()
            .filter(|s| {
                s.title.to_ascii_lowercase().contains(&needle)
                    || s.id.to_ascii_lowercase().contains(&needle)
                    || s.cwd.to_ascii_lowercase().contains(&needle)
            })
            .collect()
    }

    pub fn selected_item<'a>(&'a self, current_cwd: Option<&str>) -> Option<&'a SessionSummary> {
        self.filtered_items(current_cwd).get(self.selected).copied()
    }

    pub fn toggle_scope(&mut self, current_cwd: Option<&str>) {
        if !has_cwd(current_cwd) {
            self.scope = Scope::All;
            return;
        }
        self.scope = match self.scope {
            Scope::Project => Scope::All,
            Scope::All => Scope::Project,
        };
        self.selected = 0;
    }
}

fn has_cwd(cwd: Option<&str>) -> bool {
    cwd.is_some_and(|c| !c.is_empty())
}

/// Parse the JSON array returned by `sessions/list`.
pub fn parse_list(value: Value) -> Result<Vec<SessionSummary>, String> {
    let items: Vec<SessionSummary> = serde_json::from_value(value)
        .map_err(|e| format!("invalid sessions/list response: {e}"))?;
    if items.iter().any(|s| s.id.is_empty()) {
        return Err("invalid sessions/list entry: empty id".into());
    }
    Ok(items)
}

/// Compact relative age for a session's `updated` epoch ms.
pub fn format_age(updated_ms: u64, now_ms: u64) -> String {
    if updated_ms == 0 {
        return String::new();
    }
    let secs = now_ms.saturating_sub(updated_ms) / 1_000;
    if secs < 60 {
        "now".into()
    } else if secs < 3_600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h", secs / 3_600)
    } else if secs < 86_400 * 14 {
        format!("{}d", secs / 86_400)
    } else if secs < 86_400 * 60 {
        format!("{}w", secs / (86_400 * 7))
    } else if secs < 86_400 * 365 {
        format!("{}mo", secs / (86_400 * 30))
    } else {
        format!("{}y", secs / (86_400 * 365))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runes_protocol::ui::TitleSource;
    use serde_json::json;

    fn sample() -> Vec<SessionSummary> {
        vec![
            SessionSummary {
                id: "s-new".into(),
                title: "Fix login bug".into(),
                title_source: TitleSource::Named,
                cwd: "/proj/a".into(),
                updated: 2_000,
            },
            SessionSummary {
                id: "s-other".into(),
                title: "Refactor parser".into(),
                title_source: TitleSource::Prompt,
                cwd: "/proj/b".into(),
                updated: 1_500,
            },
            SessionSummary {
                id: "s-old".into(),
                title: "Initial setup".into(),
                title_source: TitleSource::Prompt,
                cwd: "/proj/a".into(),
                updated: 1_000,
            },
        ]
    }

    #[test]
    fn parses_sessions_list_preserving_order_and_rejects_bad_payloads() {
        let parsed = parse_list(json!([
            {"id": "s2", "title": "Second", "title_source": "named", "cwd": "/a", "updated": 200},
            {"id": "s1", "title": "First", "cwd": "/b", "updated": 100},
        ]))
        .unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].id, "s2");
        assert_eq!(parsed[0].title_source, TitleSource::Named);
        assert_eq!(parsed[1].title_source, TitleSource::Unknown);
        assert_eq!(parsed[1].id, "s1");

        assert!(parse_list(json!({"not": "an array"})).is_err());
        assert!(parse_list(json!([{"title": "no id"}])).is_err());
        assert!(parse_list(json!([{"id": ""}])).is_err());
    }

    #[test]
    fn scopes_to_current_project_by_default_toggles_all_and_filters() {
        let mut browser = SessionBrowser::new(BrowserMode::Browse, sample(), Some("/proj/a"));
        assert_eq!(browser.scope, Scope::Project);
        let ids: Vec<_> = browser
            .filtered_items(Some("/proj/a"))
            .into_iter()
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(ids, ["s-new", "s-old"]);

        browser.toggle_scope(Some("/proj/a"));
        assert_eq!(browser.scope, Scope::All);
        let ids: Vec<_> = browser
            .filtered_items(Some("/proj/a"))
            .into_iter()
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(ids, ["s-new", "s-other", "s-old"]);

        browser.filter = "parser".into();
        let ids: Vec<_> = browser
            .filtered_items(Some("/proj/a"))
            .into_iter()
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(ids, ["s-other"]);
    }

    #[test]
    fn delete_target_confirms_exact_id_refuses_current_and_filters_partial() {
        assert_eq!(
            SessionBrowser::for_delete_target(sample(), "s-new", Some("s-new")),
            DeleteOpen::RefusedCurrent
        );
        let DeleteOpen::Browser(b) =
            SessionBrowser::for_delete_target(sample(), "s-other", Some("s-new"))
        else {
            panic!("expected confirmation browser");
        };
        assert_eq!(b.confirm.as_ref().unwrap().session.id, "s-other");
        assert!(!b.confirm.as_ref().unwrap().return_to_browser);

        let DeleteOpen::Browser(b) =
            SessionBrowser::for_delete_target(sample(), "parser", Some("s-new"))
        else {
            panic!("expected filtered delete browser");
        };
        assert!(b.confirm.is_none());
        assert_eq!(b.filtered_items(None).len(), 1);
        assert_eq!(b.filtered_items(None)[0].id, "s-other");

        assert_eq!(
            SessionBrowser::for_delete_target(sample(), "nonexistent", Some("s-new")),
            DeleteOpen::NotFound
        );
    }

    #[test]
    fn formats_relative_ages() {
        let now = 10_000_000_000u64;
        assert_eq!(format_age(0, now), "");
        assert_eq!(format_age(now - 10_000, now), "now");
        assert_eq!(format_age(now - 5 * 60_000, now), "5m");
        assert_eq!(format_age(now - 3 * 3_600_000, now), "3h");
        assert_eq!(format_age(now - 4 * 86_400_000, now), "4d");
    }
}
