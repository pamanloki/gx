//! Drawing. Only the 16 terminal colors, so your theme applies.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, List, ListItem, ListState, Padding, Paragraph, Wrap};

use crate::app::{App, Ask, Mode, TABS, Tab};

fn panel(title: String) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(Color::DarkGray))
        .padding(Padding::horizontal(1))
        .title(format!(" {title} ").bold().fg(Color::Reset))
}

/// Printable version of a line from git or a file.
fn clean(s: &str) -> String {
    s.replace('\t', "    ").chars().filter(|c| !c.is_control()).collect()
}

fn diff_line(raw: &str) -> Line<'static> {
    let s = clean(raw);
    if s.starts_with("+++") || s.starts_with("---") || s.starts_with("diff ") || s.starts_with("index ") {
        Line::from(s.dim())
    } else if s.starts_with('+') {
        Line::from(s.green())
    } else if s.starts_with('-') {
        Line::from(s.red())
    } else if s.starts_with("@@") {
        Line::from(s.cyan())
    } else if s.starts_with("──") {
        Line::from(s.bold().blue())
    } else {
        Line::from(s)
    }
}

pub fn draw(app: &mut App, f: &mut Frame) {
    let [head, tabs, body, status, keys] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(f.area());

    let repo = app.repo.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let branch = if app.branch.is_empty() { "detached" } else { &app.branch };
    f.render_widget(
        Paragraph::new(Line::from(vec![
            " gx ".bold().black().on_blue(),
            format!("  {repo}").bold(),
            format!("  {branch}").magenta(),
            format!("  {}", app.sync).yellow(),
            format!("   {}", app.who).green(),
            if app.stashes > 0 { format!("   stash {}", app.stashes).cyan() } else { "".into() },
        ])),
        head,
    );

    let mut spans = vec![Span::raw(" ")];
    for (n, (tab, label)) in TABS.iter().enumerate() {
        let text = format!(" {} {label} ", n + 1);
        spans.push(if *tab == app.tab { text.bold().reversed() } else { text.dim() });
        spans.push(" ".into());
    }
    f.render_widget(Paragraph::new(Line::from(spans)), tabs);

    let [left, right] = if body.width >= 90 {
        Layout::horizontal([Constraint::Percentage(38), Constraint::Percentage(62)]).areas(body)
    } else {
        Layout::vertical([Constraint::Percentage(40), Constraint::Percentage(60)]).areas(body)
    };

    let items: Vec<ListItem> = match app.tab {
        Tab::Files => app
            .files
            .iter()
            .map(|file| {
                let (mark, style) = if file.conflicted() {
                    ("!", Style::new().red())
                } else if file.staged() {
                    ("●", Style::new().green())
                } else if !file.untracked() && file.index != ' ' {
                    ("◐", Style::new().yellow())
                } else {
                    ("○", Style::new().dim())
                };
                let kind = match (file.index, file.work) {
                    ('?', _) => "new",
                    ('A', _) => "added",
                    ('D', _) | (_, 'D') => "deleted",
                    ('R', _) => "renamed",
                    _ => "edited",
                };
                ListItem::new(Line::from(vec![
                    Span::styled(format!("{mark} "), style),
                    format!("{kind:<8}").dim(),
                    clean(&file.path).into(),
                ]))
            })
            .collect(),
        Tab::Log => app
            .log
            .iter()
            .map(|[hash, author, when, subject]| {
                ListItem::new(Line::from(vec![
                    format!("{hash} ").yellow(),
                    clean(subject).into(),
                    format!("  {} · {when}", clean(author)).dim(),
                ]))
            })
            .collect(),
        Tab::Branches => app
            .branches
            .iter()
            .map(|b| {
                let mark = if *b == app.branch { "● ".green() } else { "  ".into() };
                ListItem::new(Line::from(vec![mark, b.clone().into()]))
            })
            .collect(),
    };
    let title = TABS.iter().find(|t| t.0 == app.tab).map_or("", |t| t.1);
    let empty = items.is_empty();
    let list = List::new(items)
        .block(panel(format!("{title} {}", app.len())))
        .highlight_style(Style::new().bg(Color::DarkGray).fg(Color::White).bold());
    let mut state = ListState::default();
    state.select((!empty).then_some(app.selected));
    f.render_stateful_widget(list, left, &mut state);

    // only the visible part of a long diff is turned into widgets
    let total = app.preview.lines().count();
    let rows = right.height.saturating_sub(2) as usize;
    app.scroll = app.scroll.min(total.saturating_sub(rows).min(u16::MAX as usize) as u16);
    let lines: Vec<Line> = if empty && app.tab == Tab::Files {
        vec![Line::from("working tree clean".green())]
    } else {
        app.preview.lines().skip(app.scroll as usize).take(rows).map(diff_line).collect()
    };
    f.render_widget(Paragraph::new(lines).block(panel("preview".into())), right);

    let (text, error) = &app.message;
    let text = format!(" {}", clean(text));
    f.render_widget(Paragraph::new(if *error { text.red() } else { text.green() }), status);

    let hints: &[(&str, &str)] = match app.tab {
        Tab::Files => &[("space", "stage"), ("a", "all"), ("c", "commit"), ("p", "push"), ("t", "release"), ("e", "edit"), ("s", "stash"), ("P", "pull"), ("A", "account"), ("?", "help")],
        Tab::Log => &[("J/K", "scroll"), ("C", "amend"), ("u", "undo"), ("p", "push"), ("P", "pull"), ("A", "account"), ("?", "help")],
        Tab::Branches => &[("enter", "switch"), ("n", "new"), ("m", "merge"), ("d", "delete"), ("A", "account"), ("?", "help")],
    };
    let mut spans = vec![Span::raw(" ")];
    for (k, label) in hints {
        spans.push(k.bold().blue());
        spans.push(format!(" {label}   ").dim());
    }
    f.render_widget(Paragraph::new(Line::from(spans)), keys);

    popup(app, f);
    if app.mode == Mode::Normal {
        progress(app, f);
    }
}

/// Live output of the running push, pull or fetch.
fn progress(app: &App, f: &mut Frame) {
    const SPIN: [char; 8] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧'];
    let Some(job) = &app.job else { return };
    let elapsed = job.started.elapsed();
    let spin = SPIN[(elapsed.as_millis() / 100) as usize % SPIN.len()];

    let area = f.area();
    let w = 90.min(area.width);
    let h = 12.min(area.height);
    let rect = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
    let inner = w.saturating_sub(4) as usize;

    let mut lines: Vec<Line> = Vec::new();
    match job.percent() {
        Some(p) => {
            let width = inner.saturating_sub(5);
            let done = width * p as usize / 100;
            lines.push(Line::from(vec![
                "█".repeat(done).blue(),
                "░".repeat(width - done).dim(),
                format!(" {p:>3}%").bold(),
            ]));
        }
        None => lines.push(Line::from("talking to the remote…".dim())),
    }
    lines.push(Line::default());
    let room = (h as usize).saturating_sub(4);
    let from = job.lines.len().saturating_sub(room);
    lines.extend(job.lines[from..].iter().map(|l| Line::from(clean(l))));

    f.render_widget(Clear, rect);
    f.render_widget(Paragraph::new(lines).block(panel(format!("{spin} {} · {}s", job.name, elapsed.as_secs()))), rect);
}

fn popup(app: &App, f: &mut Frame) {
    let (title, lines): (&str, Vec<Line>) = match &app.mode {
        Mode::Normal => return,
        Mode::Commit(text) => {
            let staged = app.files.iter().any(|x| !x.untracked() && x.index != ' ');
            let title = if staged { "commit staged files" } else { "commit all files" };
            let mut lines = input(text, f.area().width);
            if text.is_empty() {
                lines[0].spans.push(app.suggestion.clone().dim());
            }
            if (text.is_empty() || app.keep_body) && !app.suggestion_body.is_empty() {
                lines.push(Line::default());
                lines.extend(app.suggestion_body.lines().map(|l| Line::from(l.to_string().dim())));
                lines.push(Line::default());
            }
            lines.push(Line::from("enter commit · tab edit suggestion · esc cancel".dim()));
            (title, lines)
        }
        Mode::Remote(text) => ("repository name", input(text, f.area().width)),
        Mode::Tag(text) => ("release version · enter tags and pushes", input(text, f.area().width)),
        Mode::Amend(text) => ("amend last commit", input(text, f.area().width)),
        Mode::NewBranch(text) => ("new branch", input(text, f.area().width)),
        Mode::Confirm(ask) => {
            let (title, what, warn) = match ask {
                Ask::Discard => (
                    "discard changes",
                    app.files.get(app.selected).map(|x| clean(&x.path)).unwrap_or_default(),
                    "This cannot be undone. A new file gets deleted.",
                ),
                Ask::Undo => (
                    "undo last commit",
                    app.log.first().map(|c| clean(&c[3])).unwrap_or_default(),
                    "Changes stay staged. If it was pushed, the next push is rejected.",
                ),
                Ask::Merge(b) => ("merge into current branch", b.clone(), "Conflicts are resolved in your editor."),
                Ask::Delete(b) => ("delete branch", b.clone(), "Only works if it is fully merged."),
            };
            (title, vec![
                Line::from(what.bold()),
                Line::from(warn.red()),
                Line::from("y = yes, any other key = cancel".dim()),
            ])
        }
        Mode::Accounts(at) => {
            let mut lines: Vec<Line> = app
                .accounts
                .iter()
                .enumerate()
                .map(|(i, a)| {
                    let row = format!(" {:<12} {} ", a.name, a.host);
                    Line::from(if i == *at { row.reversed() } else { row.into() })
                })
                .collect();
            lines.push(Line::from(clean(&app.remote).dim()));
            ("switch account", lines)
        }
        Mode::Output(text) => {
            let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
            let mut lines: Vec<Line> = all[all.len().saturating_sub(12)..].iter().map(|l| Line::from(clean(l))).collect();
            if let Some(hint) = crate::hint::for_output(text) {
                lines.push(Line::default());
                lines.push(Line::from(hint.yellow().bold()));
            }
            lines.push(Line::from("press any key · L opens this again".dim()));
            ("git said", lines)
        }
        Mode::Help => ("keys", [
            "j k        move          J K    scroll preview",
            "tab 1 2 3  change view   g G    top / bottom",
            "space      stage file    a      stage all",
            "e          edit file     d      discard file",
            "c          commit        C      amend",
            "u          undo commit   f      fetch",
            "p          push          P      pull",
            "s          stash         S      stash pop",
            "enter      switch        n      new branch",
            "m          merge         d      delete branch",
            "A          account       r      refresh",
            "L          last git log  t      release (tag)",
            "q          quit",
        ]
        .map(Line::from)
        .to_vec()),
    };
    let area = f.area();
    let w = if matches!(app.mode, Mode::Output(_)) { 90 } else { 64 }.min(area.width);
    let inner = w.saturating_sub(4).max(1) as usize;
    let rows: usize = lines.iter().map(|l| l.width().div_ceil(inner).max(1)).sum();
    let h = (rows as u16 + 2).min(area.height);
    let rect = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
    f.render_widget(Clear, rect);
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }).block(panel(title.into())), rect);
}

/// Single line input that keeps the end of long text in sight.
fn input(text: &str, width: u16) -> Vec<Line<'static>> {
    let room = 64.min(width).saturating_sub(6) as usize;
    let skip = text.chars().count().saturating_sub(room);
    vec![Line::from(vec![text.chars().skip(skip).collect::<String>().into(), "▏".blue()])]
}
