//! State and key handling.

use std::io;
use std::process::Command;

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::accounts::{self, Account};
use crate::git::{File, Repo};
use crate::job::Job;
use crate::release;
use crate::suggest;

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Files,
    Log,
    Branches,
}

pub const TABS: [(Tab, &str); 3] = [(Tab::Files, "Files"), (Tab::Log, "Log"), (Tab::Branches, "Branches")];

#[derive(PartialEq)]
pub enum Mode {
    Normal,
    Commit(String),
    Amend(String),
    NewBranch(String),
    /// repository name for a new origin
    Remote(String),
    Tag(String),
    Confirm(Ask),
    Accounts(usize),
    Help,
    /// what a failed push or pull said
    Output(String),
}

/// Actions that wait for a "y".
#[derive(PartialEq, Clone)]
pub enum Ask {
    Discard,
    Undo,
    Merge(String),
    Delete(String),
}

pub struct App {
    pub repo: Repo,
    pub tab: Tab,
    pub mode: Mode,
    pub files: Vec<File>,
    pub log: Vec<[String; 4]>,
    pub branches: Vec<String>,
    pub branch: String,
    pub remote: String,
    pub who: String,
    pub sync: String,
    pub stashes: usize,
    pub job: Option<Job>,
    /// output of the latest push, pull or fetch
    pub log_text: String,
    /// offered in the commit box
    pub suggestion: String,
    pub suggestion_body: String,
    /// the suggestion was used or edited, so its details still apply
    pub keep_body: bool,
    pub accounts: Vec<Account>,
    pub selected: usize,
    pub preview: String,
    preview_key: String,
    pub scroll: u16,
    /// (text, is error)
    pub message: (String, bool),
}

impl App {
    pub fn new(repo: Repo) -> App {
        let mut app = App {
            repo,
            tab: Tab::Files,
            mode: Mode::Normal,
            files: Vec::new(),
            log: Vec::new(),
            branches: Vec::new(),
            branch: String::new(),
            remote: String::new(),
            who: String::new(),
            sync: String::new(),
            stashes: 0,
            job: None,
            log_text: String::new(),
            suggestion: String::new(),
            suggestion_body: String::new(),
            keep_body: false,
            accounts: accounts::load(),
            selected: 0,
            preview: String::new(),
            preview_key: String::new(),
            scroll: 0,
            message: (String::new(), false),
        };
        app.refresh();
        app
    }

    pub fn len(&self) -> usize {
        match self.tab {
            Tab::Files => self.files.len(),
            Tab::Log => self.log.len(),
            Tab::Branches => self.branches.len(),
        }
    }

    /// A new repository starts by asking who it belongs to.
    pub fn setup(&mut self) {
        self.message = ("new repository: pick an account".into(), false);
        self.mode = Mode::Accounts(0);
    }

    pub fn refresh(&mut self) {
        // keep the cursor on the same file when the list changes
        let current = self.files.get(self.selected).map(|f| f.path.clone());
        self.files = self.repo.status();
        if self.tab == Tab::Files
            && let Some(i) = self.files.iter().position(|f| Some(&f.path) == current.as_ref())
        {
            self.selected = i;
        }
        self.log = self
            .repo
            .read(&["log", "-n", "200", "--format=%h%x09%an%x09%ar%x09%s"])
            .lines()
            .filter_map(|l| {
                let mut f = l.splitn(4, '\t').map(str::to_string);
                Some([f.next()?, f.next()?, f.next()?, f.next()?])
            })
            .collect();
        self.branches = self.repo.read(&["branch", "--format=%(refname:short)"]).lines().map(str::to_string).collect();
        self.branch = self.repo.line(&["branch", "--show-current"]);
        self.remote = self.repo.line(&["config", "--get", "remote.origin.url"]);
        self.who = format!("{} <{}>", self.repo.line(&["config", "user.name"]), self.repo.line(&["config", "user.email"]));
        let counts = self.repo.line(&["rev-list", "--left-right", "--count", "@{upstream}...HEAD"]);
        self.sync = match counts.split_once('\t') {
            Some((down, up)) => format!("↑{up} ↓{down}"),
            None => "not pushed".into(),
        };
        self.stashes = self.repo.read(&["stash", "list"]).lines().count();
        self.selected = self.selected.min(self.len().saturating_sub(1));
        self.preview_key.clear();
        self.update_preview();
    }

    pub fn update_preview(&mut self) {
        let i = self.selected;
        let key = match self.tab {
            Tab::Files => self.files.get(i).map(|f| format!("f{}{}{}", f.index, f.work, f.path)),
            Tab::Log => self.log.get(i).map(|c| format!("l{}", c[0])),
            Tab::Branches => self.branches.get(i).map(|b| format!("b{b}")),
        }
        .unwrap_or_default();
        if key == self.preview_key && !key.is_empty() {
            return;
        }
        let text = match self.tab {
            Tab::Files => self.files.get(i).map(|f| self.repo.diff(f)),
            Tab::Log => self.log.get(i).map(|c| self.repo.read(&["show", "--stat", "-p", "--no-ext-diff", &c[0]])),
            Tab::Branches => self.branches.get(i).map(|b| self.repo.read(&["log", "-n", "50", "--oneline", b, "--"])),
        }
        .unwrap_or_default();
        // a refresh of the same item keeps the scroll position
        if self.preview != text {
            self.preview = text;
            self.scroll = 0;
        }
        self.preview_key = key;
    }

    fn done(&mut self, result: Result<(), String>, ok: &str) {
        self.message = match result {
            Ok(()) => (ok.to_string(), false),
            Err(e) => (e, true),
        };
        self.refresh();
    }

    /// Enter in one of the text boxes.
    fn submit(&mut self, text: &str) {
        let mode = std::mem::replace(&mut self.mode, Mode::Normal);
        let (result, ok) = match mode {
            Mode::Commit(_) => (self.commit(text), "committed"),
            Mode::Amend(_) => {
                // only the subject changes, the body is kept
                let body = self.repo.line(&["log", "-1", "--format=%b"]);
                let mut args = vec!["commit", "-q", "--amend", "-m", text];
                if !body.is_empty() {
                    args.extend(["-m", &body]);
                }
                (self.repo.apply(&args), "amended")
            }
            Mode::NewBranch(_) => (self.repo.apply(&["switch", "-c", text]), "branch created"),
            Mode::Remote(_) => (self.add_remote(text), "remote set: c to commit, p to push"),
            Mode::Tag(_) => return self.tag(text),
            _ => return,
        };
        self.done(result, ok);
    }

    fn has_staged(&self) -> bool {
        self.files.iter().any(|f| !f.untracked() && f.index != ' ')
    }

    /// Commits what is staged, or everything when nothing is.
    fn commit(&mut self, message: &str) -> Result<(), String> {
        if !self.has_staged() {
            self.repo.apply(&["add", "-A"])?;
        }
        let mut args = vec!["commit", "-q", "-m", message];
        if self.keep_body && !self.suggestion_body.is_empty() {
            args.extend(["-m", &self.suggestion_body]);
        }
        self.repo.apply(&args)
    }

    /// The account in use is the one whose host and email match this repo.
    fn add_remote(&mut self, name: &str) -> Result<(), String> {
        let email = self.repo.line(&["config", "--local", "user.email"]);
        let account = self
            .accounts
            .iter()
            .find(|a| a.email.as_deref().unwrap_or("") == email)
            .ok_or("pick an account first (A)")?;
        let url = format!("git@{}:{}/{}.git", account.host, account.name, name.trim_end_matches(".git"));
        self.repo.apply(&["remote", "add", "origin", &url])
    }

    /// Tag and push; for Rust projects the version is written and committed first.
    fn tag(&mut self, version: &str) {
        let result = (|| {
            let files = release::set_version(&self.repo.root, version)?;
            if !files.is_empty() {
                let message = format!("release {version}");
                let mut add = vec!["add", "--"];
                add.extend(&files);
                self.repo.apply(&add)?;
                let mut commit = vec!["commit", "-q", "-m", &message, "--"];
                commit.extend(&files);
                self.repo.apply(&commit)?;
            }
            self.repo.apply(&["tag", "-a", version, "-m", version])
        })();
        match result {
            Ok(()) => {
                self.refresh();
                let tag = format!("refs/tags/{version}");
                self.network(&["push", "-u", "origin", "HEAD", &tag]);
            }
            Err(e) => self.done(Err(e), ""),
        }
    }

    fn confirmed(&mut self, ask: Ask) {
        let (r, ok) = match ask {
            Ask::Discard => match self.files.get(self.selected) {
                Some(f) => (self.repo.discard(f), "discarded"),
                None => return,
            },
            Ask::Undo => (self.repo.apply(&["reset", "-q", "--soft", "HEAD~1"]), "commit undone, changes kept"),
            Ask::Merge(b) => (self.repo.apply(&["merge", "--no-edit", &b]), "merged"),
            // -d refuses branches with unmerged work
            Ask::Delete(b) => (self.repo.apply(&["branch", "-d", &b]), "branch deleted"),
        };
        self.done(r, ok);
    }

    fn edit(&mut self, term: &mut DefaultTerminal) -> io::Result<()> {
        let Some(file) = self.files.get(self.selected) else {
            return Ok(());
        };
        let path = self.repo.root.join(&file.path);
        if !path.is_file() {
            self.message = ("file does not exist".into(), true);
            return Ok(());
        }
        let editor = std::env::var("VISUAL")
            .or_else(|_| std::env::var("EDITOR"))
            .unwrap_or_else(|_| "nvim".into());
        let mut words = editor.split_whitespace();
        let mut cmd = Command::new(words.next().unwrap_or("vi"));
        cmd.args(words).arg(path);
        ratatui::restore();
        let result = cmd.status();
        *term = ratatui::init();
        self.done(result.map(|_| ()).map_err(|e| format!("{editor}: {e}")), "");
        Ok(())
    }

    fn show(&mut self, tab: Tab) {
        self.tab = tab;
        self.selected = 0;
        self.preview_key.clear();
        self.update_preview();
    }

    fn network(&mut self, args: &[&str]) {
        let name = args[0].to_string();
        // without a terminal git stays silent unless asked for progress
        let mut args = args.to_vec();
        args.insert(1, "--progress");
        match Job::start(&name, self.repo.quiet_command(&args)) {
            Ok(job) => {
                self.message.0.clear();
                self.job = Some(job);
            }
            Err(e) => self.message = (format!("{name}: {e}"), true),
        }
    }

    pub fn poll_job(&mut self) {
        let Some(job) = &mut self.job else { return };
        let Some(ok) = job.poll() else { return };
        let Some(job) = self.job.take() else { return };
        let name = &job.name;
        self.log_text = job.lines.join("\n");
        // git reports success even when putting the stash back conflicted
        let clash = self.log_text.contains("autostash resulted in conflicts");
        if ok && !clash {
            // git's last word: the updated ref, "up to date", and so on
            let last = job.lines.last().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "));
            let summary = match last {
                Some(l) => format!("{name} done · {l}"),
                None => format!("{name} done"),
            };
            self.done(Ok(()), &summary);
        } else {
            let what = if clash { "needs a fix" } else { "failed" };
            self.done(Err(format!("{name} {what} · L shows the log")), "");
            if self.mode == Mode::Normal {
                self.mode = Mode::Output(self.log_text.clone());
            }
        }
    }

    /// Returns false to quit.
    pub fn key(&mut self, key: KeyEvent, term: &mut DefaultTerminal) -> io::Result<bool> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            return Ok(false);
        }
        match &mut self.mode {
            Mode::Commit(text) | Mode::Amend(text) | Mode::NewBranch(text) | Mode::Remote(text) | Mode::Tag(text) => match key.code {
                KeyCode::Esc => self.mode = Mode::Normal,
                KeyCode::Backspace => {
                    text.pop();
                }
                KeyCode::Char(c) if !ctrl => text.push(c),
                // take the suggestion to change it
                KeyCode::Tab => {
                    if matches!(self.mode, Mode::Commit(_))
                        && let Mode::Commit(text) = &mut self.mode
                        && text.is_empty()
                    {
                        text.clone_from(&self.suggestion);
                        self.keep_body = true;
                    }
                }
                KeyCode::Enter => {
                    let mut text = text.trim().to_string();
                    if text.is_empty() && matches!(self.mode, Mode::Commit(_)) {
                        text.clone_from(&self.suggestion);
                        self.keep_body = true;
                    }
                    if !text.is_empty() {
                        self.submit(&text);
                    }
                }
                _ => {}
            },
            Mode::Confirm(ask) => {
                let ask = ask.clone();
                self.mode = Mode::Normal;
                if key.code == KeyCode::Char('y') {
                    self.confirmed(ask);
                }
            }
            Mode::Accounts(at) => match key.code {
                KeyCode::Char('j') | KeyCode::Down => *at = (*at + 1).min(self.accounts.len().saturating_sub(1)),
                KeyCode::Char('k') | KeyCode::Up => *at = at.saturating_sub(1),
                KeyCode::Enter => {
                    let account = self.accounts.get(*at).cloned();
                    self.mode = Mode::Normal;
                    if let Some(a) = account {
                        let r = accounts::switch(&self.repo, &a);
                        self.done(r, &format!("using {}", a.name));
                        if self.remote.is_empty() && !self.message.1 {
                            let folder = self.repo.root.file_name().unwrap_or_default();
                            self.mode = Mode::Remote(folder.to_string_lossy().replace(' ', "-"));
                        }
                    }
                }
                _ => self.mode = Mode::Normal,
            },
            Mode::Help | Mode::Output(_) => self.mode = Mode::Normal,
            Mode::Normal => return self.normal(key.code, term),
        }
        Ok(true)
    }

    fn normal(&mut self, code: KeyCode, term: &mut DefaultTerminal) -> io::Result<bool> {
        let last = self.len().saturating_sub(1);
        // while git is busy, only looking around is allowed
        if let Some(job) = &self.job {
            let looking = matches!(code, KeyCode::Char('j' | 'k' | 'g' | 'G' | 'J' | 'K' | '1' | '2' | '3' | '?')
                | KeyCode::Down | KeyCode::Up | KeyCode::PageDown | KeyCode::PageUp | KeyCode::Tab);
            if !looking {
                self.message = (format!("wait for {} (ctrl-c quits anyway)", job.name), true);
                return Ok(true);
            }
        }
        match code {
            KeyCode::Char('q') | KeyCode::Esc => return Ok(false),
            KeyCode::Char('j') | KeyCode::Down => self.selected = (self.selected + 1).min(last),
            KeyCode::Char('k') | KeyCode::Up => self.selected = self.selected.saturating_sub(1),
            KeyCode::Char('g') => self.selected = 0,
            KeyCode::Char('G') => self.selected = last,
            KeyCode::Char('J') | KeyCode::PageDown => self.scroll = self.scroll.saturating_add(8),
            KeyCode::Char('K') | KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(8),
            KeyCode::Tab => {
                let at = TABS.iter().position(|t| t.0 == self.tab).unwrap_or(0);
                self.show(TABS[(at + 1) % TABS.len()].0);
            }
            KeyCode::Char('1') => self.show(Tab::Files),
            KeyCode::Char('2') => self.show(Tab::Log),
            KeyCode::Char('3') => self.show(Tab::Branches),
            KeyCode::Char('?') => self.mode = Mode::Help,
            KeyCode::Char('L') => {
                if self.log_text.is_empty() {
                    self.message = ("no push, pull or fetch yet".into(), false);
                } else {
                    self.mode = Mode::Output(self.log_text.clone());
                }
            }
            KeyCode::Char('A') => self.mode = Mode::Accounts(0),
            KeyCode::Char('r') => {
                self.message.0.clear();
                self.refresh();
            }
            KeyCode::Char('p') => {
                if self.remote.is_empty() {
                    self.message = ("no remote yet: pick an account".into(), false);
                    self.mode = Mode::Accounts(0);
                } else {
                    let upstream = !self.repo.line(&["rev-parse", "--abbrev-ref", "@{upstream}"]).is_empty();
                    let args: &[&str] = if upstream { &["push"] } else { &["push", "-u", "origin", "HEAD"] };
                    self.network(args);
                }
            }
            KeyCode::Char('t') => {
                if self.remote.is_empty() {
                    self.message = ("no remote yet: press p first".into(), true);
                } else if self.log.is_empty() || !self.files.is_empty() {
                    self.message = ("commit everything first (c)".into(), true);
                } else {
                    let tags = self.repo.read(&["tag", "--sort=-v:refname"]);
                    let tags: Vec<&str> = tags.lines().collect();
                    self.mode = Mode::Tag(release::suggest(&self.repo.root, &tags));
                }
            }
            KeyCode::Char('P') => self.network(&["pull", "--rebase", "--autostash"]),
            KeyCode::Char(' ') if self.tab == Tab::Files => {
                if let Some(f) = self.files.get(self.selected) {
                    let r = self.repo.toggle(f);
                    self.done(r, "");
                }
            }
            KeyCode::Char('a') if self.tab == Tab::Files => {
                let all = self.files.iter().all(File::staged);
                let args: &[&str] = if all { &["reset", "-q"] } else { &["add", "-A"] };
                let r = self.repo.apply(args);
                self.done(r, "");
            }
            KeyCode::Char('c') if self.tab == Tab::Files => {
                if self.files.is_empty() {
                    self.message = ("nothing to commit".into(), false);
                } else if self.files.iter().any(File::conflicted) {
                    self.message = ("resolve the conflicts first".into(), true);
                } else {
                    (self.suggestion, self.suggestion_body) =
                        suggest::message(&self.repo, &self.files, self.log.is_empty());
                    self.keep_body = false;
                    self.mode = Mode::Commit(String::new());
                }
            }
            KeyCode::Char('d') if self.tab == Tab::Files => match self.files.get(self.selected) {
                Some(f) if f.conflicted() => self.message = ("resolve the conflict first".into(), true),
                Some(_) => self.mode = Mode::Confirm(Ask::Discard),
                None => {}
            },
            KeyCode::Enter if self.tab == Tab::Branches => {
                if let Some(b) = self.branches.get(self.selected).cloned() {
                    let r = self.repo.apply(&["switch", &b]);
                    self.done(r, &format!("on {b}"));
                }
            }
            KeyCode::Char('e') if self.tab == Tab::Files => self.edit(term)?,
            KeyCode::Char('C') if self.tab != Tab::Branches => {
                let subject = self.repo.line(&["log", "-1", "--format=%s"]);
                if !subject.is_empty() {
                    self.mode = Mode::Amend(subject);
                }
            }
            KeyCode::Char('u') if self.tab != Tab::Branches => {
                if self.repo.line(&["rev-parse", "-q", "--verify", "HEAD~1"]).is_empty() {
                    self.message = ("no earlier commit to go back to".into(), true);
                } else {
                    self.mode = Mode::Confirm(Ask::Undo);
                }
            }
            KeyCode::Char('s') => {
                if self.files.is_empty() {
                    self.message = ("nothing to stash".into(), true);
                } else {
                    let r = self.repo.apply(&["stash", "push", "-q", "-u"]);
                    self.done(r, "stashed, S brings it back");
                }
            }
            KeyCode::Char('S') => {
                let r = self.repo.apply(&["stash", "pop", "-q"]);
                self.done(r, "stash restored");
            }
            KeyCode::Char('f') => self.network(&["fetch", "--prune"]),
            KeyCode::Char('m') | KeyCode::Char('d') if self.tab == Tab::Branches => {
                if let Some(b) = self.branches.get(self.selected).cloned() {
                    if b == self.branch {
                        self.message = ("that is the current branch".into(), true);
                    } else if code == KeyCode::Char('m') {
                        self.mode = Mode::Confirm(Ask::Merge(b));
                    } else {
                        self.mode = Mode::Confirm(Ask::Delete(b));
                    }
                }
            }
            KeyCode::Char('n') if self.tab == Tab::Branches => self.mode = Mode::NewBranch(String::new()),
            _ => {}
        }
        self.update_preview();
        Ok(true)
    }
}
