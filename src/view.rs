//! Drawing. Only the 16 terminal colors, so your theme applies.

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, BorderType, Clear, HighlightSpacing, List, ListItem, ListState, Padding, Paragraph, Wrap,
};

use crate::app::{App, Ask, Mode, TABS, Tab};
use crate::git::File;

fn panel(title: String) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(Color::DarkGray))
        .padding(Padding::horizontal(1))
        .title(format!(" {title} ").bold().fg(Color::Reset))
}

fn plural(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// Each account keeps its own color.
fn account_color(app: &App) -> Color {
    const COLORS: [Color; 4] = [Color::Green, Color::Magenta, Color::Cyan, Color::Yellow];
    let at = app.account().and_then(|a| app.accounts.iter().position(|b| b == a));
    at.map_or(Color::Gray, |i| COLORS[i % COLORS.len()])
}

fn header(app: &App) -> Vec<Span<'static>> {
    let repo = app.repo.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let branch = match app.unfinished {
        Some(what) => format!("{what} in progress"),
        None if app.branch.is_empty() => "detached".into(),
        None => app.branch.clone(),
    };
    let sync = match (app.ahead, app.behind) {
        _ if app.unfinished.is_some() => String::new(),
        (None, _) => "not pushed".to_string(),
        (Some(0), 0) => "in sync".into(),
        (Some(up), 0) => format!("{up} to push"),
        (Some(0), down) => format!("{down} to pull"),
        (Some(up), down) => format!("{up} to push, {down} to pull"),
    };
    let name = app.account().map_or_else(|| app.who.clone(), |a| a.name.clone());
    let mut left = vec![
        " ".into(),
        format!(" {name} ").bold().black().bg(account_color(app)),
        format!("  {repo}").bold(),
        format!("  {branch}").magenta(),
        format!("  {sync}").yellow(),
    ];
    if app.stashes > 0 {
        left.push(format!("  stash {}", app.stashes).cyan());
    }
    if !app.ci.is_empty() {
        let color = match app.ci.chars().next() {
            Some('✓') => Color::Green,
            Some('✗') => Color::Red,
            _ => Color::Yellow,
        };
        left.push(format!("  {}", app.ci).fg(color));
    }
    left
}

/// Tabs as solid blocks on a strip, the tool's name in a block on the right.
fn top_bar(f: &mut Frame, area: Rect, views: &[(String, bool)]) {
    let row = Rect { height: area.height.min(1), ..area };
    let strip = Style::new().bg(Color::DarkGray).fg(Color::White);
    let block = Style::new().bg(Color::Blue).fg(Color::Black);
    let mut spans = Vec::new();
    for (n, (label, on)) in views.iter().enumerate() {
        let style = if *on { block } else { strip };
        let (name, count) = label.split_once(" (").map_or((label.as_str(), None), |(a, b)| (a, Some(b)));
        let title = Span::styled(format!(" {} {name}", n + 1), style);
        spans.push(if *on { title.bold() } else { title });
        if let Some(count) = count {
            let count = Span::styled(format!(" ({count}"), style);
            spans.push(if *on { count } else { count.fg(Color::Gray).dim() });
        }
        spans.push(Span::styled(" ", style));
        spans.push(Span::styled(" ", strip));
    }
    f.render_widget(Paragraph::new(Line::from(spans)).style(strip), row);
    let name = " gx ".bold().fg(Color::Black).bg(Color::Blue);
    f.render_widget(Paragraph::new(name).right_aligned(), row);
}

/// What to do now: the keys and their effect.
fn next_step(app: &App) -> (String, Vec<(&'static str, &'static str)>) {
    let conflicts = app.files.iter().filter(|x| x.conflicted()).count();
    if let Some(what) = app.unfinished {
        return if conflicts > 0 {
            (plural(conflicts, "conflict"), vec![("e", "fix"), ("space", "mark fixed"), ("X", "abort")])
        } else {
            (format!("{what} ready"), vec![("enter", "continue"), ("X", "abort")])
        };
    }
    if conflicts > 0 {
        (plural(conflicts, "conflict"), vec![("e", "fix"), ("space", "mark fixed")])
    } else if !app.files.is_empty() {
        (format!("{} changed", plural(app.files.len(), "file")), vec![("Q", "commit + push"), ("c", "commit only")])
    } else if app.log.is_empty() {
        ("empty repository".into(), vec![("e", "add some files")])
    } else if app.remote.is_empty() {
        ("no remote yet".into(), vec![("p", "set one up")])
    } else if app.behind > 0 {
        (format!("{} on the remote", plural(app.behind, "new commit")), vec![("P", "pull")])
    } else if app.ahead != Some(0) {
        let what = app.ahead.map_or_else(|| "branch not pushed".into(), |n| format!("{} not pushed", plural(n, "commit")));
        (what, vec![("p", "push")])
    } else {
        match &app.last_tag {
            Some((tag, since)) if *since > 0 => (format!("{} since {tag}", plural(*since, "commit")), vec![("t", "release")]),
            _ => ("all done".into(), vec![("o", "open on GitHub")]),
        }
    }
}

fn keys_line(lead: Span<'static>, keys: &[(&str, &str)]) -> Line<'static> {
    let mut spans = vec![Span::raw(" "), lead];
    for (k, label) in keys {
        spans.push(k.to_string().bold().blue());
        spans.push(format!(" {label}   ").dim());
    }
    Line::from(spans)
}

fn file_row(file: &File) -> ListItem<'static> {
    let (mark, style) = if file.conflicted() {
        ("!", Style::new().red())
    } else if file.staged() {
        ("●", Style::new().green())
    } else if !file.untracked() && file.index != ' ' {
        ("◐", Style::new().yellow())
    } else {
        ("○", Style::new().dim())
    };
    let (kind, color) = match (file.index, file.work) {
        _ if file.conflicted() => ("conflict", Color::Red),
        ('?', _) | ('A', _) => ("new", Color::Green),
        ('D', _) | (_, 'D') => ("deleted", Color::Red),
        ('R', _) => ("renamed", Color::Cyan),
        _ => ("edited", Color::Yellow),
    };
    let path = clean(&file.path);
    let split = path.rfind('/').map_or(0, |i| i + 1);
    let (folder, name) = path.split_at(split);
    ListItem::new(Line::from(vec![
        Span::styled(format!("{mark} "), style),
        format!("{kind:<9}").fg(color),
        folder.to_string().dim(),
        name.to_string().into(),
    ]))
}

fn log_row(app: &App, [hash, author, when, subject, refs]: &[String; 5]) -> ListItem<'static> {
    let mut spans = vec![
        if app.unpushed.contains(hash) { "↑ ".yellow().bold() } else { "  ".into() },
        format!("{hash} ").dim(),
    ];
    for tag in refs.split(", ").filter_map(|r| r.strip_prefix("tag: ")) {
        spans.push(format!(" {} ", clean(tag)).black().on_yellow());
        spans.push(" ".into());
    }
    spans.push(clean(subject).into());
    spans.push(format!("  {} · {when}", clean(author)).dim());
    ListItem::new(Line::from(spans))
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
    let [head, body, status, next, keys] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(3),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(f.area());

    let views: Vec<(String, bool)> = TABS.iter().map(|(tab, label)| (label.to_string(), *tab == app.tab)).collect();
    top_bar(f, head, &views);

    let [left, right] = if body.width >= 90 {
        Layout::horizontal([Constraint::Percentage(38), Constraint::Percentage(62)]).areas(body)
    } else {
        Layout::vertical([Constraint::Percentage(40), Constraint::Percentage(60)]).areas(body)
    };

    let items: Vec<ListItem> = match app.tab {
        Tab::Files => app.files.iter().map(file_row).collect(),
        Tab::Log => app.log.iter().map(|c| log_row(app, c)).collect(),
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
        .highlight_symbol(Line::from("▌".blue()))
        .highlight_spacing(HighlightSpacing::Always)
        .highlight_style(Style::new().bg(Color::DarkGray).bold());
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
    let subject = match app.tab {
        Tab::Files => app.files.get(app.selected).map(|x| clean(&x.path)),
        Tab::Log => app.log.get(app.selected).map(|c| c[0].clone()),
        Tab::Branches => app.branches.get(app.selected).map(|b| clean(b)),
    };
    let mut block = panel(subject.unwrap_or_else(|| "preview".into()));
    if app.tab == Tab::Files && !empty {
        let count = |mark: char, other: &str| app.preview.lines().filter(|l| l.starts_with(mark) && !l.starts_with(other)).count();
        let stats = Line::from(vec![format!(" +{}", count('+', "+++")).green(), format!(" -{} ", count('-', "---")).red()]);
        block = block.title(stats.right_aligned());
    }
    f.render_widget(Paragraph::new(lines).block(block), right);

    let (text, error) = &app.message;
    let line = if let Mode::Find(query) = &app.mode {
        Line::from(vec![format!(" / {query}").yellow(), "▏".blue(), "   ↑↓ next · enter done".dim()])
    } else {
        let mut spans = header(app);
        let text = format!("   {}", clean(text));
        spans.push(if *error { text.red() } else { text.green() });
        Line::from(spans)
    };
    f.render_widget(Paragraph::new(line), status);

    let (what, actions) = next_step(app);
    f.render_widget(Paragraph::new(keys_line(format!("{what}  →  ").bold(), &actions)), next);

    let hints: &[(&str, &str)] = match app.tab {
        Tab::Files => &[("space", "stage"), ("d", "discard"), ("i", "ignore"), ("/", "search"), ("?", "help")],
        Tab::Log => &[("C", "amend"), ("u", "undo"), ("T", "release tag"), ("o", "releases"), ("/", "search"), ("?", "help")],
        Tab::Branches => &[("enter", "switch"), ("n", "new"), ("m", "merge"), ("d", "delete"), ("/", "search"), ("?", "help")],
    };
    f.render_widget(Paragraph::new(keys_line("".into(), hints)), keys);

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
        // shown on the status line instead, so the list stays visible
        Mode::Normal | Mode::Find(_) => return,
        Mode::Commit(text) => {
            let staged = app.files.iter().any(|x| !x.untracked() && x.index != ' ');
            let title = match (staged, app.then_push) {
                (true, false) => "commit staged files",
                (false, false) => "commit all files",
                (true, true) => "commit staged files + push",
                (false, true) => "commit all files + push",
            };
            let mut lines = input(text, f.area().width);
            if text.is_empty() {
                lines[0].spans.push(app.suggestion.clone().dim());
            }
            if (text.is_empty() || app.keep_body) && !app.suggestion_body.is_empty() {
                lines.push(Line::default());
                lines.extend(app.suggestion_body.lines().map(|l| Line::from(l.to_string().dim())));
                lines.push(Line::default());
            }
            lines.push(Line::from(
                if app.then_push { "enter commit + push · tab edit · esc cancel" } else { "enter commit · tab edit · esc cancel" }.dim(),
            ));
            (title, lines)
        }
        Mode::Remote(text) => ("repository name", input(text, f.area().width)),
        Mode::Tag(text) => ("release version · enter tags and pushes", input(text, f.area().width)),
        Mode::Amend(text) => ("amend last commit", input(text, f.area().width)),
        Mode::NewBranch(text) => ("new branch", input(text, f.area().width)),
        Mode::Confirm(ask) => {
            let yes = "y = yes, any other key = cancel";
            let (title, what, warn, keys) = match ask {
                Ask::Discard => (
                    "discard changes",
                    app.files.get(app.selected).map(|x| clean(&x.path)).unwrap_or_default(),
                    "This cannot be undone. A new file gets deleted.",
                    yes,
                ),
                Ask::Undo => (
                    "undo last commit",
                    app.log.first().map(|c| clean(&c[3])).unwrap_or_default(),
                    "Changes stay staged. If it was pushed, the next push is rejected.",
                    yes,
                ),
                Ask::Merge(b) => ("merge into current branch", b.clone(), "Conflicts are resolved in your editor.", yes),
                Ask::Delete(b) => ("delete branch", b.clone(), "Only works if it is fully merged.", yes),
                Ask::Abort => ("abort", app.unfinished.unwrap_or("").into(), "Your conflict fixes are thrown away.", yes),
                Ask::Risky { files, .. } => (
                    "commit these files?",
                    files.iter().take(8).map(|x| clean(x)).collect::<Vec<_>>().join("\n"),
                    "Once pushed, a secret stays in the history.",
                    "y = commit anyway, any other key = cancel",
                ),
                Ask::Create(slug) => (
                    "repository not found",
                    slug.clone(),
                    "Create it on GitHub and push?",
                    "y = private, p = public, any other key = cancel",
                ),
                Ask::Release { tag, rebuild } => (
                    "release",
                    tag.clone(),
                    if *rebuild {
                        "The tag moves to the current commit and the workflow runs again."
                    } else {
                        "Publish a release from this tag."
                    },
                    yes,
                ),
            };
            let mut lines: Vec<Line> = what.lines().map(|l| Line::from(l.to_string().bold())).collect();
            lines.push(Line::from(warn.red()));
            lines.push(Line::from(keys.dim()));
            (title, lines)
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
            "Q          commit + push      c    commit",
            "p          push               P    pull",
            "t          new release        T    release last tag",
            "space      stage file         a    stage all",
            "e          edit file          d    discard file",
            "i          ignore file        o    open on GitHub",
            "C          amend              u    undo commit",
            "s          stash              S    stash pop",
            "f          fetch              r    refresh",
            "enter      switch / continue  X    abort rebase or merge",
            "n m d      new, merge, delete branch",
            "A          account            L    last git log",
            "j k g G    move               J K  scroll preview",
            "/          search",
            "tab 1 2 3  change view        q    quit",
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
