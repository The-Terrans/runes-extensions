//! Drawing. Reads `App`, writes nothing back except scroll sizes.

use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

use runes_protocol::provider::ThinkingLevel;
use runes_protocol::ui::{ContextInfo, TitleSource};

use super::app::{now_ms, App, Entry, Pending, Question, ToolState};
use super::complete::{self, Popup};
use super::sessions::{format_age, BrowserMode, Scope};
use super::wrap::{clip, sanitize, width, wrap, wrap_cursor};

const MAX_INPUT_ROWS: usize = 8;
const MAX_COMPLETE_ROWS: usize = 8;
const PROMPT: &str = "❯ ";

fn dim() -> Style {
    Style::new().fg(Color::DarkGray)
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    let selecting = matches!(
        app.pending.front().map(|q| &q.request),
        Some(Question::Select { .. })
    );
    let browsing_sessions = !selecting && app.sessions.is_some();
    let configuring = !selecting && !browsing_sessions && app.config_menu.is_some();
    let input_width = (area.width as usize).saturating_sub(width(PROMPT)).max(1);
    let (input_lines, (cur_row, cur_col)) =
        wrap_cursor(app.editor.text(), app.editor.cursor(), input_width);
    let bottom_height = if selecting {
        let q = app.pending.front().unwrap();
        let max_rows = (area.height as usize).saturating_sub(5).clamp(1, 10);
        let visible = q.filtered_options().len().clamp(1, max_rows);
        (visible + 2) as u16
    } else if browsing_sessions {
        let browser = app.sessions.as_ref().unwrap();
        if browser.confirm.is_some() {
            4
        } else {
            let cwd = app.hello.as_ref().map(|h| h.cwd.as_str());
            let max_rows = (area.height as usize).saturating_sub(5).clamp(1, 10);
            let visible = browser.filtered_items(cwd).len().clamp(1, max_rows);
            (visible + 2) as u16
        }
    } else if configuring {
        (app.config_rows().len().clamp(1, 8) + 2) as u16
    } else {
        input_lines.len().clamp(1, MAX_INPUT_ROWS) as u16 + 1
    };
    let popup_height = if selecting || browsing_sessions || configuring {
        0
    } else {
        app.completion
            .as_ref()
            .filter(|p| !p.items.is_empty())
            .map(|p| {
                // Reserve at least 1 row each for header, transcript, input, and footer.
                let budget = (area.height as usize).saturating_sub(3 + bottom_height as usize);
                if budget < 2 {
                    0
                } else {
                    let rows = p.items.len().min(MAX_COMPLETE_ROWS).min(budget - 1);
                    (rows + 1) as u16
                }
            })
            .unwrap_or(0)
    };

    let [header, body, completion_area, bottom, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(1),
        Constraint::Length(popup_height),
        Constraint::Length(bottom_height),
        Constraint::Length(1),
    ])
    .areas(area);

    draw_header(frame, header, app);
    draw_transcript(frame, body, app);
    if popup_height > 0 {
        if let Some(popup) = app.completion.as_ref() {
            draw_completion(frame, completion_area, popup);
        }
    }

    if selecting {
        draw_select(frame, bottom, app.pending.front().unwrap());
    } else if browsing_sessions {
        draw_sessions(frame, bottom, app);
    } else if configuring {
        draw_config_menu(frame, bottom, app);
    } else {
        let rows = (bottom_height as usize).saturating_sub(1).max(1);
        // Input box: a rule on top, then the text. Scroll it so the cursor stays visible.
        let block = Block::new().borders(Borders::TOP).border_style(dim());
        let inner = block.inner(bottom);
        frame.render_widget(block, bottom);
        let first = cur_row.saturating_sub(rows - 1);
        let lines: Vec<Line> = input_lines
            .iter()
            .enumerate()
            .skip(first)
            .take(rows)
            .map(|(i, l)| {
                let lead = if i == 0 { PROMPT } else { "  " };
                Line::from(vec![
                    Span::styled(lead, Style::new().fg(Color::Cyan)),
                    Span::raw(l.clone()),
                ])
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), inner);
        frame.set_cursor_position(Position::new(
            inner.x + (width(PROMPT) + cur_col) as u16,
            inner.y + (cur_row - first) as u16,
        ));
    }

    draw_footer(frame, footer, app);
}

fn draw_completion(frame: &mut Frame, area: Rect, popup: &Popup) {
    let block = Block::new()
        .borders(Borders::TOP)
        .border_style(Style::new().fg(Color::Cyan));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let cols = inner.width as usize;
    let visible = inner.height as usize;
    let start = popup
        .selected
        .saturating_sub(visible / 2)
        .min(popup.items.len().saturating_sub(visible));
    let slice = &popup.items[start..(start + visible).min(popup.items.len())];
    let label_width = slice
        .iter()
        .map(|i| width(&i.label))
        .max()
        .unwrap_or(0)
        .min(cols.saturating_sub(4));

    let lines: Vec<Line> = slice
        .iter()
        .enumerate()
        .map(|(offset, item)| {
            let i = start + offset;
            let selected = i == popup.selected;
            let lead = if selected { PROMPT } else { "  " };
            let style = if selected {
                Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let max_label = cols.saturating_sub(width(lead));
            let label = clip(&item.label, max_label);
            let mut spans = vec![Span::styled(format!("{lead}{label}"), style)];
            if !item.detail.is_empty() {
                let pad = label_width.saturating_sub(width(&label)) + 2;
                let used = width(lead) + width(&label) + pad;
                if cols > used + 4 {
                    let detail = clip(&item.detail, cols - used);
                    spans.push(Span::raw(" ".repeat(pad)));
                    spans.push(Span::styled(detail, dim()));
                }
            }
            Line::from(spans)
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

fn draw_sessions(frame: &mut Frame, area: Rect, app: &App) {
    let Some(browser) = app.sessions.as_ref() else {
        return;
    };
    if let Some(confirm) = &browser.confirm {
        let block = Block::new()
            .borders(Borders::TOP)
            .border_style(Style::new().fg(Color::Red));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if inner.height == 0 || inner.width == 0 {
            return;
        }
        let cols = inner.width as usize;
        let title = sanitize(&confirm.session.title);
        let id = sanitize(&confirm.session.id);
        let mut detail = format!("  {id}");
        if !confirm.session.cwd.is_empty() {
            detail.push_str(&format!(
                " · {}",
                short_path(&sanitize(&confirm.session.cwd))
            ));
        }
        let lines = vec![
            Line::styled(
                clip("Delete session? This permanently removes its log.", cols),
                Style::new().fg(Color::Red).add_modifier(Modifier::BOLD),
            ),
            Line::raw(clip(&format!("  {title}"), cols)),
            Line::styled(clip(&detail, cols), dim()),
        ];
        frame.render_widget(Paragraph::new(lines), inner);
        return;
    }

    let cwd = app.hello.as_ref().map(|h| h.cwd.as_str());
    let current_id = app.hello.as_ref().map(|h| h.session_id.as_str());
    let scoped_total = browser.scoped_items(cwd).len();
    let matches = browser.filtered_items(cwd);
    let accent = match browser.mode {
        BrowserMode::Browse => Color::Cyan,
        BrowserMode::Delete => Color::Red,
    };
    let block = Block::new()
        .borders(Borders::TOP)
        .border_style(Style::new().fg(accent));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let cols = inner.width as usize;
    let visible = (inner.height as usize).saturating_sub(1).max(1);
    let mode_label = match browser.mode {
        BrowserMode::Browse => "Sessions",
        BrowserMode::Delete => "Delete session",
    };
    let scope_label = match browser.scope {
        Scope::Project => "[project]",
        Scope::All => "[all]",
    };
    let header_raw = format!(
        "{mode_label} {scope_label} ({}/{scoped_total}) · filter: {}",
        matches.len(),
        sanitize(&browser.filter),
    );
    let header = clip(&header_raw, cols);
    let mut lines = vec![Line::styled(
        header.clone(),
        Style::new().fg(accent).add_modifier(Modifier::BOLD),
    )];

    if matches.is_empty() {
        let msg = if browser.filter.is_empty() && browser.scope == Scope::Project {
            "  (no sessions in this project · Tab for all)"
        } else if browser.filter.is_empty() {
            "  (no sessions)"
        } else {
            "  (no matching sessions)"
        };
        lines.push(Line::styled(clip(msg, cols), dim()));
    } else {
        let now = now_ms();
        let start = browser
            .selected
            .saturating_sub(visible / 2)
            .min(matches.len().saturating_sub(visible));
        for (i, s) in matches.iter().enumerate().skip(start).take(visible) {
            let selected = i == browser.selected;
            let is_current = current_id == Some(s.id.as_str());
            let lead = if selected { PROMPT } else { "  " };
            let title = sanitize(&s.title);
            let (source, source_style) = match s.title_source {
                TitleSource::Named => ("[named]  ", Style::new().fg(Color::Magenta)),
                TitleSource::Prompt => ("[prompt] ", dim()),
                TitleSource::Empty | TitleSource::Unknown => ("", dim()),
            };
            let source = if cols >= 28 { source } else { "" };
            let badge = if is_current { " [current]" } else { "" };

            // The random suffix distinguishes sessions without crowding out the project.
            let short_id = s.id.rsplit('-').next().unwrap_or(&s.id);
            let mut meta_parts = vec![sanitize(short_id)];
            let age = format_age(s.updated, now);
            if !age.is_empty() {
                meta_parts.push(age);
            }
            if browser.scope == Scope::All && !s.cwd.is_empty() {
                let project = short_path(&sanitize(&s.cwd));
                let project = if width(&project) > cols / 3 {
                    project.rsplit('/').next().unwrap_or(&project)
                } else {
                    &project
                };
                meta_parts.push(clip(project, cols / 3));
            }
            let meta = meta_parts.join(" · ");

            let lead_w = width(lead) + width(source);
            let badge_w = width(badge);
            let meta_w = width(&meta);
            let show_meta = !meta.is_empty() && cols > lead_w + badge_w + meta_w + 10;
            let title_room = if show_meta {
                cols.saturating_sub(lead_w + badge_w + meta_w + 2)
            } else {
                cols.saturating_sub(lead_w + badge_w)
            };
            let title_clipped = clip(&title, title_room);
            let title_style = if selected {
                Style::new().fg(accent).add_modifier(Modifier::BOLD)
            } else if s.title_source == TitleSource::Empty {
                dim()
            } else {
                Style::default()
            };
            let mut spans = vec![
                Span::styled(lead, title_style),
                Span::styled(source, source_style),
                Span::styled(title_clipped.clone(), title_style),
            ];
            if !badge.is_empty() {
                spans.push(Span::styled(
                    badge,
                    Style::new().fg(Color::Green).add_modifier(Modifier::BOLD),
                ));
            }
            if show_meta {
                let used = lead_w + width(&title_clipped) + badge_w;
                let pad = cols.saturating_sub(used + meta_w).max(2);
                spans.push(Span::raw(" ".repeat(pad)));
                spans.push(Span::styled(meta, dim()));
            }
            lines.push(Line::from(spans));
        }
    }
    frame.render_widget(Paragraph::new(lines), inner);
    let cur_x = width(&header).min(cols.saturating_sub(1)) as u16;
    frame.set_cursor_position(Position::new(inner.x + cur_x, inner.y));
}

fn draw_config_menu(frame: &mut Frame, area: Rect, app: &App) {
    let Some(menu) = app.config_menu else {
        return;
    };
    let rows = app.config_rows();
    let block = Block::new()
        .borders(Borders::TOP)
        .border_style(Style::new().fg(Color::Cyan));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let cols = inner.width as usize;
    let mut lines = vec![Line::styled(
        clip("TUI config (~/.runes/config.json)", cols),
        Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
    )];
    let key_width = rows.iter().map(|r| width(r.key)).max().unwrap_or(0);
    for (i, row) in rows.iter().enumerate() {
        let selected = i == menu.selected;
        let lead = if selected { PROMPT } else { "  " };
        let key_style = if selected {
            Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        let (pill, pill_style) = if row.enabled {
            ("[on] ", Style::new().fg(Color::Green).add_modifier(Modifier::BOLD))
        } else {
            ("[off]", dim())
        };
        let pad = key_width.saturating_sub(width(row.key)) + 2;
        let mut spans = vec![
            Span::styled(format!("{lead}{}", row.key), key_style),
            Span::raw(" ".repeat(pad)),
            Span::styled(pill, pill_style),
        ];
        let used = width(lead) + width(row.key) + pad + width(pill) + 2;
        if cols > used + 4 {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(clip(row.description, cols - used), dim()));
        }
        lines.push(Line::from(spans));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn draw_select(frame: &mut Frame, area: Rect, q: &Pending) {
    let Question::Select { title, options } = &q.request else {
        return;
    };
    let matches = q.filtered_options();
    let block = Block::new()
        .borders(Borders::TOP)
        .border_style(Style::new().fg(Color::Yellow));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let cols = inner.width as usize;
    let visible = (inner.height as usize).saturating_sub(1).max(1);
    let header_prefix = format!("{title} ({}/{}) · filter: ", matches.len(), options.len());
    let header = clip(&format!("{header_prefix}{}", q.filter), cols);
    let mut lines = vec![Line::styled(
        header.clone(),
        Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD),
    )];

    if matches.is_empty() {
        lines.push(Line::styled(clip("  (no matching options)", cols), dim()));
    } else {
        let start = q
            .selected
            .saturating_sub(visible / 2)
            .min(matches.len().saturating_sub(visible));
        let numbered = options.len() <= 9 && q.filter.is_empty();
        for (i, opt) in matches.iter().enumerate().skip(start).take(visible) {
            let lead = if i == q.selected {
                PROMPT.to_string()
            } else if numbered {
                format!("{}. ", i + 1)
            } else {
                "  ".to_string()
            };
            let text = clip(&format!("{lead}{opt}"), cols);
            let style = if i == q.selected {
                Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            lines.push(Line::styled(text, style));
        }
    }
    frame.render_widget(Paragraph::new(lines), inner);
    let cur_x = width(&header).min(cols.saturating_sub(1)) as u16;
    frame.set_cursor_position(Position::new(inner.x + cur_x, inner.y));
}

fn draw_header(frame: &mut Frame, area: Rect, app: &App) {
    let left = match &app.hello {
        Some(h) => {
            let model = if h.model.is_empty() {
                "(no model)"
            } else {
                h.model.as_str()
            };
            format!(" runes · {model} · {} · {}", short_path(&h.cwd), h.session_id)
        }
        None => " runes · starting…".to_string(),
    };
    let mut right_spans: Vec<Span<'static>> = Vec::new();
    let has_model = app.hello.as_ref().is_some_and(|h| !h.model.is_empty());
    if has_model {
        let style = if app.thinking == ThinkingLevel::Default {
            dim()
        } else {
            Style::new().fg(Color::Cyan)
        };
        right_spans.push(Span::styled(format!("think:{}", app.thinking), style));
        right_spans.push(Span::styled(" · ", dim()));
    }
    if let Some((ctx_text, ctx_style)) = format_context(app.context) {
        right_spans.push(Span::styled(ctx_text, ctx_style));
        right_spans.push(Span::styled(" · ", dim()));
    }
    let (status, status_style) = match app.busy {
        Some(start) => (
            format!("● working {:.1}s ", start.elapsed().as_secs_f64()),
            Style::new().fg(Color::Yellow),
        ),
        None => ("idle ".to_string(), dim()),
    };
    right_spans.push(Span::styled(status, status_style));

    let right_width: usize = right_spans.iter().map(|s| width(s.content.as_ref())).sum();
    let room = (area.width as usize).saturating_sub(right_width);
    let left = clip(&left, room);
    let pad = room.saturating_sub(width(&left));
    let mut spans = vec![
        Span::styled(left, Style::new().add_modifier(Modifier::BOLD)),
        Span::raw(" ".repeat(pad)),
    ];
    spans.extend(right_spans);
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn format_context(ctx: ContextInfo) -> Option<(String, Style)> {
    match (ctx.used_tokens, ctx.window_tokens) {
        (Some(used), Some(win)) if win > 0 => {
            let pct = ((used as f64 / win as f64) * 100.0).round() as u64;
            let style = if pct >= 90 {
                Style::new().fg(Color::Red)
            } else if pct >= 70 {
                Style::new().fg(Color::Yellow)
            } else {
                dim()
            };
            Some((
                format!("{}/{} ({pct}%)", fmt_tokens(used), fmt_tokens(win)),
                style,
            ))
        }
        (None, Some(win)) if win > 0 => Some((format!("0/{} (0%)", fmt_tokens(win)), dim())),
        (Some(used), _) => Some((format!("{} ctx", fmt_tokens(used)), dim())),
        _ => None,
    }
}

fn fmt_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 10_000 {
        format!("{}k", n / 1_000)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

/// A path with the home directory shortened to `~`.
fn short_path(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && path.starts_with(&home) => {
            format!("~{}", &path[home.len()..])
        }
        _ => path.to_string(),
    }
}

fn draw_transcript(frame: &mut Frame, area: Rect, app: &mut App) {
    let lines = transcript_lines(&app.entries, area.width as usize, app.show_thinking);
    let height = area.height as usize;
    let bottom = lines.len().saturating_sub(height);

    let s = &mut app.scroll;
    s.total = lines.len();
    s.height = height;
    if s.follow || s.top >= bottom {
        s.follow = true;
        s.top = bottom;
    }

    let visible: Vec<Line> = lines.into_iter().skip(s.top).take(height).collect();
    frame.render_widget(Paragraph::new(visible), area);
}

fn draw_footer(frame: &mut Frame, area: Rect, app: &App) {
    if let Some(q) = app.pending.front() {
        let hint = match &q.request {
            Question::Confirm { .. } => format!(" {} asks · y yes · n or Esc no", q.from),
            Question::Select { options, .. } => {
                if options.len() <= 9 && q.filter.is_empty() {
                    " ↑↓ choose · Enter pick · 1-9 pick · type to filter · Esc cancel".to_string()
                } else {
                    " ↑↓/PgUp/PgDn choose · type to filter · Backspace edit · Enter pick · Esc cancel"
                        .to_string()
                }
            }
        };
        let text = clip(&hint, area.width as usize);
        let style = Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD);
        frame.render_widget(Paragraph::new(Span::styled(text, style)), area);
        return;
    }
    if let Some(browser) = app.sessions.as_ref() {
        if browser.confirm.is_some() {
            let text = clip(" y delete · n or Esc cancel", area.width as usize);
            let style = Style::new().fg(Color::Red).add_modifier(Modifier::BOLD);
            frame.render_widget(Paragraph::new(Span::styled(text, style)), area);
            return;
        }
        if let Some(flash) = &app.flash {
            let text = clip(&format!(" {flash}"), area.width as usize);
            let style = Style::new().fg(Color::Yellow);
            frame.render_widget(Paragraph::new(Span::styled(text, style)), area);
            return;
        }
        let (hint, color) = match browser.mode {
            BrowserMode::Browse => (
                " ↑↓ choose · Enter resume · Tab project/all · Del delete · type to filter · Esc",
                Color::Cyan,
            ),
            BrowserMode::Delete => (
                " ↑↓ choose · Enter/Del delete · Tab project/all · type to filter · Esc close",
                Color::Red,
            ),
        };
        let text = clip(hint, area.width as usize);
        frame.render_widget(
            Paragraph::new(Span::styled(text, Style::new().fg(color))),
            area,
        );
        return;
    }
    if app.config_menu.is_some() {
        let text = clip(" Enter/Space toggle · ↑↓ choose · Esc close", area.width as usize);
        let style = Style::new().fg(Color::Cyan);
        frame.render_widget(Paragraph::new(Span::styled(text, style)), area);
        return;
    }
    if let Some(flash) = &app.flash {
        let text = clip(&format!(" {flash}"), area.width as usize);
        let style = Style::new().fg(Color::Yellow);
        frame.render_widget(Paragraph::new(Span::styled(text, style)), area);
        return;
    }
    if let Some(popup) = app.completion.as_ref().filter(|p| !p.items.is_empty()) {
        let hint = match popup.kind {
            complete::Kind::Command => " Tab complete · Enter run · ↑↓ choose · Esc close",
            complete::Kind::File => " Tab/Enter insert · ↑↓ choose · Esc close",
        };
        let text = clip(hint, area.width as usize);
        let style = Style::new().fg(Color::Cyan);
        frame.render_widget(Paragraph::new(Span::styled(text, style)), area);
        return;
    }
    let text = if !app.scroll.follow {
        " scrolled up · PgDn to return to the bottom"
    } else if app.busy.is_some() {
        " Esc stop · PgUp/PgDn scroll · type ahead, send when done"
    } else {
        " Enter send · Alt+Enter newline · ↑↓ history · PgUp/PgDn scroll · /help · Ctrl+D quit"
    };
    let text = clip(text, area.width as usize);
    frame.render_widget(Paragraph::new(Span::styled(text, dim())), area);
}

/// Turn the transcript into wrapped, styled lines for a given width.
pub fn transcript_lines(
    entries: &[Entry],
    cols: usize,
    show_thinking: bool,
) -> Vec<Line<'static>> {
    let cols = cols.max(4);
    let mut out: Vec<Line<'static>> = Vec::new();

    for (i, entry) in entries.iter().enumerate() {
        match entry {
            Entry::User(text) => {
                if i > 0 {
                    out.push(Line::default());
                }
                let bold = Style::new().add_modifier(Modifier::BOLD);
                for (j, l) in wrap(text.trim_end(), cols - 2).into_iter().enumerate() {
                    let lead = if j == 0 { PROMPT } else { "  " };
                    out.push(Line::from(vec![
                        Span::styled(
                            lead,
                            Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(l, bold),
                    ]));
                }
            }
            Entry::Thinking(text) => {
                if !show_thinking || text.trim().is_empty() {
                    continue;
                }
                let style = Style::new()
                    .fg(Color::DarkGray)
                    .add_modifier(Modifier::ITALIC);
                for l in wrap(text.trim_end(), cols - 2) {
                    out.push(Line::styled(format!("│ {l}"), style));
                }
            }
            Entry::Assistant(text) => {
                for l in wrap(text.trim_end(), cols) {
                    out.push(Line::from(l));
                }
            }
            Entry::Tool { label, state, .. } => {
                let (mark, color, summary) = match state {
                    ToolState::Running => ("⚙", Color::Yellow, ""),
                    ToolState::Ok(s) => ("✓", Color::Green, s.as_str()),
                    ToolState::Failed(s) => ("✗", Color::Red, s.as_str()),
                };
                let head = format!("  {mark} {label}");
                let head = clip(&head, cols);
                let room = cols.saturating_sub(width(&head) + 3);
                let mut spans = vec![Span::styled(head, Style::new().fg(color))];
                if !summary.is_empty() && room > 8 {
                    spans.push(Span::styled(format!(" · {}", clip(summary, room)), dim()));
                }
                out.push(Line::from(spans));
            }
            Entry::LoginUrl(text) => {
                // No indentation or inserted spaces inside the link when selecting across rows.
                for l in wrap(text, cols) {
                    out.push(Line::styled(l, Style::new().fg(Color::Cyan)));
                }
            }
            Entry::Notice(text) => {
                for l in wrap(text, cols - 2) {
                    out.push(Line::styled(format!("  {l}"), dim()));
                }
            }
            Entry::Error(text) => {
                for l in wrap(&format!("error: {text}"), cols) {
                    out.push(Line::styled(l, Style::new().fg(Color::Red)));
                }
            }
            Entry::TurnEnd(text) => out.push(Line::styled(format!("  · {text}"), dim())),
            Entry::Question(text) => {
                let style = Style::new().fg(Color::Yellow).add_modifier(Modifier::BOLD);
                for (j, l) in wrap(text, cols - 2).into_iter().enumerate() {
                    let lead = if j == 0 { "? " } else { "  " };
                    out.push(Line::styled(format!("{lead}{l}"), style));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::Terminal;

    #[test]
    fn draws_completion_popup_and_survives_tiny_terminals() {
        let mut app = App::new();
        app.key(KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
        assert!(app.completion.is_some());

        let mut term = Terminal::new(TestBackend::new(60, 16)).unwrap();
        term.draw(|f| draw(f, &mut app)).unwrap();
        let screen: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(screen.contains("/help"), "{screen}");
        assert!(screen.contains("Tab complete"), "{screen}");

        // Tiny terminal hides the popup cleanly without panicking.
        let mut tiny = Terminal::new(TestBackend::new(20, 4)).unwrap();
        tiny.draw(|f| draw(f, &mut app)).unwrap();
    }

    #[test]
    fn header_renders_thinking_and_context_metadata() {
        let mut app = App::new();
        app.apply(runes_protocol::ui::Event::Hello(
            runes_protocol::ui::Hello {
                session_id: "abc".into(),
                session_path: "/tmp/abc.jsonl".into(),
                model: "openrouter/free".into(),
                thinking: ThinkingLevel::High,
                thinking_levels: vec![],
                context: ContextInfo {
                    used_tokens: Some(12_800),
                    window_tokens: Some(128_000),
                },
                cwd: "/tmp".into(),
                protocol: 1,
                commands: vec![],
                tools: vec![],
            },
        ));
        let mut term = Terminal::new(TestBackend::new(100, 10)).unwrap();
        term.draw(|f| draw(f, &mut app)).unwrap();
        let screen: String = term
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(screen.contains("think:high"), "{screen}");
        assert!(screen.contains("12k/128k (10%)"), "{screen}");
    }

    #[test]
    fn config_menu_renders_and_toggles_thinking_visibility_live() {
        let mut app = App::new();
        app.entries.push(Entry::Thinking("secret plan".into()));
        app.entries.push(Entry::Assistant("final answer".into()));
        app.open_config_menu();

        let render = |app: &mut App| -> String {
            let mut term = Terminal::new(TestBackend::new(80, 12)).unwrap();
            term.draw(|f| draw(f, app)).unwrap();
            term.backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect()
        };

        let shown = render(&mut app);
        assert!(shown.contains("secret plan"), "{shown}");
        assert!(shown.contains("show_thinking"), "{shown}");
        assert!(shown.contains("[on]"), "{shown}");

        app.show_thinking = false;
        let hidden = render(&mut app);
        assert!(!hidden.contains("secret plan"), "{hidden}");
        assert!(hidden.contains("final answer"), "{hidden}");
        assert!(hidden.contains("[off]"), "{hidden}");
    }

    #[test]
    fn sessions_browser_and_delete_confirm_render_and_survive_tiny_terminals() {
        use super::super::sessions::SessionSummary;

        let mut app = App::new();
        app.apply(runes_protocol::ui::Event::Hello(
            runes_protocol::ui::Hello {
                session_id: "s-cur".into(),
                session_path: "/tmp/s-cur.jsonl".into(),
                model: "openrouter/free".into(),
                thinking: ThinkingLevel::Default,
                thinking_levels: vec![],
                context: ContextInfo::default(),
                cwd: "/proj/a".into(),
                protocol: 1,
                commands: vec![],
                tools: vec![],
            },
        ));
        app.open_sessions_browser(
            vec![
                SessionSummary {
                    id: "s-cur".into(),
                    title: "Active chat".into(),
                    title_source: TitleSource::Named,
                    cwd: "/proj/a".into(),
                    updated: now_ms(),
                },
                SessionSummary {
                    id: "s-old".into(),
                    title: "Old chat".into(),
                    title_source: TitleSource::Prompt,
                    cwd: "/proj/a".into(),
                    updated: now_ms().saturating_sub(3_600_000),
                },
            ],
            String::new(),
        );

        let render = |app: &mut App, w: u16, h: u16| -> String {
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            term.draw(|f| draw(f, app)).unwrap();
            term.backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect()
        };

        let list = render(&mut app, 90, 14);
        assert!(list.contains("Sessions [project]"), "{list}");
        assert!(list.contains("[named]  Active chat"), "{list}");
        assert!(list.contains("[prompt] Old chat"), "{list}");
        assert!(list.contains("[current]"), "{list}");
        assert!(list.contains("Old chat"), "{list}");

        // Move to Old chat and open delete confirmation.
        app.key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.key(KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE));
        let confirm = render(&mut app, 90, 14);
        assert!(confirm.contains("Delete session?"), "{confirm}");
        assert!(confirm.contains("Old chat"), "{confirm}");
        assert!(confirm.contains("s-old"), "{confirm}");

        // Tiny terminal does not panic.
        let _ = render(&mut app, 20, 4);

        // Cancelling and choosing the current session just closes the picker.
        app.key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        app.key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(
            app.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            super::super::app::Action::None
        );
        assert!(app.sessions.is_none());
    }
}
