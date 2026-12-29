//! State and key handling.

use std::collections::{HashSet, VecDeque};
use std::io;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::accounts::{self, Account};
use crate::gh;
use crate::git::{File, Repo};
use crate::job::Job;
use crate::release;
use crate::safety;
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
    /// jumping to what is typed
    Find(String),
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
    Abort,
    /// commit although some files look wrong
    Risky { message: String, files: Vec<String> },
    /// make the missing GitHub repository, then push
    Create(String),
    /// publish or rebuild the release of a tag
    Release { tag: String, rebuild: bool },
}

/// A command waiting for the one before it.
pub struct Step {
    name: &'static str,
    cmd: Command,
}

pub struct App {
    pub repo: Repo,
    pub tab: Tab,
    pub mode: Mode,
    pub files: Vec<File>,
    /// hash, author, age, subject, refs
    pub log: Vec<[String; 5]>,
    pub unpushed: HashSet<String>,
    /// None when the branch has no upstream
    pub ahead: Option<usize>,
    pub behind: usize,
    /// "rebase" or "merge" waiting to be finished
    pub unfinished: Option<&'static str>,
    /// newest version tag and the number of commits after it
    pub last_tag: Option<(String, usize)>,
    /// the newest workflow run
    pub ci: String,
    ci_reply: Option<Receiver<String>>,
    ci_next: Option<Instant>,
    /// keep asking until then, a new run takes a moment to show up
    ci_until: Instant,
    queue: VecDeque<Step>,
    /// said once the queue has finished
    warning: Option<String>,
    /// the commit being written is pushed afterwards
    pub then_push: bool,
    pub branches: Vec<String>,
    pub branch: String,
    pub remote: String,
    pub who: String,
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
            unpushed: HashSet::new(),
            ahead: None,
            behind: 0,
            unfinished: None,
            last_tag: None,
            ci: String::new(),
            ci_reply: None,
            ci_next: None,
            ci_until: Instant::now(),
            queue: VecDeque::new(),
            warning: None,
            then_push: false,
            branches: Vec::new(),
            branch: String::new(),
            remote: String::new(),
            who: String::new(),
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
        app.auto_account();
        app.watch_ci(Duration::ZERO);
        app
    }

    /// The account that owns this repository's host.
    pub fn account(&self) -> Option<&Account> {
        let (host, _) = accounts::split_url(&self.remote)?;
        self.accounts.iter().find(|a| a.host == host)
    }

    /// "owner/repo" of origin.
    fn slug(&self) -> Option<String> {
        let (_, path) = accounts::split_url(&self.remote)?;
        Some(path.trim_end_matches('/').trim_end_matches(".git").to_string())
    }

    /// A repository owned by one of the accounts uses that account.
    fn auto_account(&mut self) {
        let Some(slug) = self.slug() else { return };
        let owner = slug.split('/').next().unwrap_or("");
        let Some(a) = self.accounts.iter().find(|a| a.name.eq_ignore_ascii_case(owner)).cloned() else {
            return;
        };
        let host = accounts::split_url(&self.remote).map(|u| u.0.to_string()).unwrap_or_default();
        // only known GitHub hosts are rewritten
        if host != "github.com" && !self.accounts.iter().any(|x| x.host == host) {
            return;
        }
        let email = self.repo.line(&["config", "--local", "user.email"]);
        if host == a.host && email == a.email.as_deref().unwrap_or("") {
            return;
        }
        let result = accounts::switch(&self.repo, &a);
        self.done(result, &format!("switched to {}, the owner of this repo", a.name));
    }

    fn gh(&self, args: &[&str]) -> Result<Command, String> {
        let account = self.account().ok_or("origin is not on a known account")?;
        gh::command(&account.name, args)
    }

    fn watch_ci(&mut self, delay: Duration) {
        if gh::has_workflows(&self.repo.root) && self.account().is_some() {
            self.ci_next = Some(Instant::now() + delay);
            self.ci_until = Instant::now() + Duration::from_secs(60);
        }
    }

    pub fn poll_ci(&mut self) {
        if let Some(reply) = &self.ci_reply {
            let Ok(line) = reply.try_recv() else { return };
            self.ci_reply = None;
            let run = gh::describe_run(&line);
            let running = run.as_ref().is_some_and(|r| r.1);
            self.ci = run.map(|r| r.0).unwrap_or_default();
            if running || Instant::now() < self.ci_until {
                self.ci_next = Some(Instant::now() + Duration::from_secs(15));
            }
        } else if self.ci_next.is_some_and(|at| Instant::now() >= at) {
            self.ci_next = None;
            let Some(slug) = self.slug() else { return };
            let query = r#".[0] // empty | [.status, (.conclusion // ""), .headBranch] | @tsv"#;
            let args = ["run", "list", "-R", &slug, "-L", "1", "--json", "status,conclusion,headBranch", "--jq", query];
            let Ok(mut cmd) = self.gh(&args) else { return };
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let out = cmd.output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
                let _ = tx.send(out.unwrap_or_default());
            });
            self.ci_reply = Some(rx);
        }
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
            .read(&["log", "-n", "200", "--format=%h%x09%an%x09%ar%x09%s%x09%D"])
            .lines()
            .filter_map(|l| {
                let mut f = l.splitn(5, '\t').map(str::to_string);
                Some([f.next()?, f.next()?, f.next()?, f.next()?, f.next()?])
            })
            .collect();
        self.branches = self.repo.read(&["branch", "--format=%(refname:short)"]).lines().map(str::to_string).collect();
        self.branch = self.repo.line(&["branch", "--show-current"]);
        self.remote = self.repo.line(&["config", "--get", "remote.origin.url"]);
        self.who = format!("{} <{}>", self.repo.line(&["config", "user.name"]), self.repo.line(&["config", "user.email"]));
        let counts = self.repo.line(&["rev-list", "--left-right", "--count", "@{upstream}...HEAD"]);
        let counts = counts.split_once('\t');
        self.ahead = counts.and_then(|c| c.1.parse().ok());
        self.behind = counts.and_then(|c| c.0.parse().ok()).unwrap_or(0);
        self.unpushed = self.repo.read(&["log", "--format=%h", "@{upstream}..HEAD"]).lines().map(str::to_string).collect();
        self.unfinished = self.repo.unfinished();
        let tag = self.repo.line(&["tag", "--sort=-v:refname", "--merged", "HEAD"]);
        self.last_tag = tag.lines().next().map(|t| {
            let since = self.repo.line(&["rev-list", "--count", &format!("{t}..HEAD")]);
            (t.to_string(), since.parse().unwrap_or(0))
        });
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

    /// Select the first entry containing `query`, looking on from `from`.
    fn find(&mut self, query: &str, from: usize, back: bool) {
        let len = self.len();
        let query = query.to_lowercase();
        let found = (0..len)
            .map(|step| if back { (from % len + len - step) % len } else { (from + step) % len })
            .find(|&i| {
                let text = match self.tab {
                    Tab::Files => self.files[i].path.clone(),
                    Tab::Log => self.log[i].join(" "),
                    Tab::Branches => self.branches[i].clone(),
                };
                text.to_lowercase().contains(&query)
            });
        if let Some(i) = found {
            self.selected = i;
            self.update_preview();
        }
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
            Mode::Commit(_) => return self.try_commit(text),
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
            Mode::Remote(_) => (self.add_remote(text), "remote set: Q commits and pushes"),
            Mode::Tag(_) => return self.tag(text),
            _ => return,
        };
        self.done(result, ok);
    }

    fn has_staged(&self) -> bool {
        self.files.iter().any(|f| !f.untracked() && f.index != ' ')
    }

    /// Asks first when a file looks like it should stay out.
    fn try_commit(&mut self, message: &str) {
        let staged = self.has_staged();
        let paths = self.files.iter().filter(|f| !staged || (!f.untracked() && f.index != ' ')).map(|f| f.path.as_str());
        let files = safety::check(&self.repo.root, paths);
        if files.is_empty() {
            self.finish_commit(message);
        } else {
            self.mode = Mode::Confirm(Ask::Risky { message: message.to_string(), files });
        }
    }

    fn finish_commit(&mut self, message: &str) {
        let result = self.commit(message);
        let push = self.then_push && result.is_ok();
        self.done(result, "committed");
        if push {
            self.push();
        }
    }

    fn push(&mut self) {
        if self.remote.is_empty() {
            self.message = ("no remote yet: pick an account".into(), false);
            self.mode = Mode::Accounts(0);
            return;
        }
        let upstream = !self.repo.line(&["rev-parse", "--abbrev-ref", "@{upstream}"]).is_empty();
        let args: &[&str] = if upstream { &["push"] } else { &["push", "-u", "origin", "HEAD"] };
        self.network(args);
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
                let mut steps = vec![self.git_step("push", &["push", "-u", "origin", "HEAD", &tag])];
                // without a workflow, gh has to make the release
                if !gh::releases_on_tag(&self.repo.root) {
                    match self.release_step(version) {
                        Ok(step) => steps.push(step),
                        Err(e) => self.warning = Some(format!("tag pushed, no release: {e}")),
                    }
                }
                self.run(steps);
            }
            Err(e) => self.done(Err(e), ""),
        }
    }

    fn release_step(&self, tag: &str) -> Result<Step, String> {
        let slug = self.slug().ok_or("origin is not on GitHub")?;
        let cmd = self.gh(&["release", "create", tag, "-R", &slug, "--verify-tag", "--title", tag, "--generate-notes"])?;
        Ok(Step { name: "release", cmd })
    }

    /// T: the newest tag has no release yet, or its build failed.
    fn ask_release(&mut self) {
        let Some((tag, _)) = self.last_tag.clone() else {
            self.message = ("no tag yet: t makes one".into(), true);
            return;
        };
        let Some(slug) = self.slug() else {
            self.message = ("origin is not on GitHub".into(), true);
            return;
        };
        let view = self.gh(&["release", "view", &tag, "-R", &slug]).and_then(|mut c| c.output().map_err(|e| e.to_string()));
        match view {
            Ok(o) if o.status.success() => self.message = (format!("{tag} is already released (o opens it)"), false),
            Ok(o) if String::from_utf8_lossy(&o.stderr).contains("release not found") => {
                let rebuild = gh::releases_on_tag(&self.repo.root);
                if rebuild && !self.files.is_empty() {
                    self.message = ("commit everything first".into(), true);
                } else {
                    self.mode = Mode::Confirm(Ask::Release { tag, rebuild });
                }
            }
            Ok(o) => {
                let error = String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("gh failed").to_string();
                self.message = (error, true);
            }
            Err(e) => self.message = (e, true),
        }
    }

    fn release(&mut self, tag: &str, rebuild: bool) {
        let full = format!("refs/tags/{tag}");
        let steps = if rebuild {
            // the workflow only runs again when the tag arrives anew
            if let Err(e) = self.repo.apply(&["tag", "-f", "-a", tag, "-m", tag]) {
                return self.done(Err(e), "");
            }
            let remote = self.repo.quiet_command(&["ls-remote", "origin", &full]).output();
            let mut steps = Vec::new();
            if remote.is_ok_and(|o| !o.stdout.is_empty()) {
                steps.push(self.git_step("push", &["push", "origin", &format!(":{full}")]));
            }
            steps.push(self.git_step("push", &["push", "origin", "HEAD", &full]));
            steps
        } else {
            match self.release_step(tag) {
                Ok(step) => vec![self.git_step("push", &["push", "origin", &full]), step],
                Err(e) => return self.done(Err(e), ""),
            }
        };
        self.run(steps);
    }

    fn create_repository(&mut self, slug: &str, public: bool) {
        let visibility = if public { "--public" } else { "--private" };
        match self.gh(&["repo", "create", slug, visibility]) {
            Ok(cmd) => {
                let push = self.git_step("push", &["push", "-u", "origin", "HEAD"]);
                self.run(vec![Step { name: "create repo", cmd }, push]);
            }
            Err(e) => self.message = (e, true),
        }
    }

    fn resume(&mut self) {
        let Some(what) = self.unfinished else { return };
        if self.files.iter().any(File::conflicted) {
            self.message = ("fix the conflicts first: e edits, space marks fixed".into(), true);
            return;
        }
        let marker = |f: &&File| {
            std::fs::read_to_string(self.repo.root.join(&f.path))
                .is_ok_and(|t| t.lines().any(|l| l.starts_with("<<<<<<< ")))
        };
        if let Some(f) = self.files.iter().filter(|f| !f.untracked()).find(marker) {
            self.message = (format!("{} still has conflict markers", f.path), true);
            return;
        }
        let result = if what == "rebase" {
            self.repo.apply_quiet(&["rebase", "--continue"])
        } else {
            self.repo.apply_quiet(&["commit", "--no-edit"])
        };
        self.done(result, &format!("{what} finished"));
    }

    /// i: add the selected new file, or its whole new folder, to .gitignore.
    fn ignore(&mut self) {
        let Some(file) = self.files.get(self.selected) else { return };
        if !file.untracked() {
            self.message = ("only new files can be ignored".into(), true);
            return;
        }
        let mut entry = file.path.clone();
        if let Some((folder, _)) = file.path.split_once('/') {
            let prefix = format!("{folder}/");
            if self.repo.line(&["ls-files", "--", folder]).is_empty() {
                entry = prefix;
            }
        }
        let escaped: String = entry
            .chars()
            .flat_map(|c| matches!(c, '*' | '?' | '[' | '\\').then_some('\\').into_iter().chain([c]))
            .collect();
        let path = self.repo.root.join(".gitignore");
        let mut text = std::fs::read_to_string(&path).unwrap_or_default();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&format!("/{escaped}\n"));
        let result = std::fs::write(path, text).map_err(|e| format!(".gitignore: {e}"));
        self.done(result, &format!("ignoring {entry}"));
    }

    fn browse(&mut self) {
        let Some(slug) = self.slug().filter(|_| self.account().is_some()) else {
            self.message = ("origin is not on GitHub".into(), true);
            return;
        };
        let page = if self.tab == Tab::Log { "/releases" } else { "" };
        let url = format!("https://github.com/{slug}{page}");
        let opened = Command::new("xdg-open")
            .arg(&url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        self.message = match opened {
            Ok(mut child) => {
                thread::spawn(move || child.wait());
                (format!("opening {url}"), false)
            }
            Err(_) => (url, false),
        };
    }

    fn confirmed(&mut self, ask: Ask) {
        let (r, ok) = match ask {
            Ask::Abort => match self.unfinished {
                Some(what) => (self.repo.apply(&[what, "--abort"]), "aborted"),
                None => return,
            },
            Ask::Risky { message, .. } => return self.finish_commit(&message),
            Ask::Create(slug) => return self.create_repository(&slug, false),
            Ask::Release { tag, rebuild } => return self.release(&tag, rebuild),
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

    fn git_step(&self, name: &'static str, args: &[&str]) -> Step {
        // without a terminal git stays silent unless asked for progress
        let mut args = args.to_vec();
        args.insert(1, "--progress");
        Step { name, cmd: self.repo.quiet_command(&args) }
    }

    fn network(&mut self, args: &[&str]) {
        let name = match args[0] {
            "pull" => "pull",
            "fetch" => "fetch",
            _ => "push",
        };
        let step = self.git_step(name, args);
        self.run(vec![step]);
    }

    /// Runs the steps one after another, stopping at the first failure.
    fn run(&mut self, steps: Vec<Step>) {
        self.log_text.clear();
        self.queue = steps.into();
        self.next_step();
    }

    fn next_step(&mut self) -> bool {
        let Some(step) = self.queue.pop_front() else { return false };
        match Job::start(step.name, step.cmd) {
            Ok(job) => {
                self.message.0.clear();
                self.job = Some(job);
            }
            Err(e) => {
                self.queue.clear();
                self.message = (format!("{}: {e}", step.name), true);
            }
        }
        true
    }

    pub fn poll_job(&mut self) {
        let Some(job) = &mut self.job else { return };
        let Some(ok) = job.poll() else { return };
        let Some(job) = self.job.take() else { return };
        let name = &job.name;
        if !self.log_text.is_empty() {
            self.log_text.push('\n');
        }
        self.log_text.push_str(&job.lines.join("\n"));
        // git reports success even when putting the stash back conflicted
        let clash = self.log_text.contains("autostash resulted in conflicts");
        if ok && !clash {
            if self.next_step() {
                return;
            }
            // the last word: the updated ref, the release address, and so on
            let last = job.lines.last().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "));
            let summary = match last {
                Some(l) => format!("{name} done · {l}"),
                None => format!("{name} done"),
            };
            self.done(Ok(()), &summary);
            if let Some(warning) = self.warning.take() {
                self.message = (warning, true);
            }
            self.watch_ci(Duration::from_secs(3));
        } else {
            self.queue.clear();
            self.warning = None;
            let what = if clash { "needs a fix" } else { "failed" };
            let missing = name == "push" && self.log_text.contains("Repository not found");
            self.done(Err(format!("{name} {what} · L shows the log")), "");
            if self.mode != Mode::Normal {
                return;
            }
            self.mode = match self.slug() {
                Some(slug) if missing && self.gh(&["--version"]).is_ok() => Mode::Confirm(Ask::Create(slug)),
                _ => Mode::Output(self.log_text.clone()),
            };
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
                match (key.code, ask) {
                    (KeyCode::Char('p'), Ask::Create(slug)) => self.create_repository(&slug, true),
                    (KeyCode::Char('y'), ask) => self.confirmed(ask),
                    _ => {}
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
            Mode::Find(text) => {
                let mut query = text.clone();
                let mut from = self.selected;
                match key.code {
                    KeyCode::Enter | KeyCode::Esc => {
                        self.mode = Mode::Normal;
                        return Ok(true);
                    }
                    KeyCode::Down => from += 1,
                    KeyCode::Up => from = from.checked_sub(1).unwrap_or(self.len().saturating_sub(1)),
                    KeyCode::Backspace => {
                        query.pop();
                    }
                    KeyCode::Char(c) if !ctrl => query.push(c),
                    _ => {}
                }
                self.find(&query, from, key.code == KeyCode::Up);
                self.mode = Mode::Find(query);
            }
            Mode::Normal => return self.normal(key.code, term),
        }
        Ok(true)
    }

    fn normal(&mut self, code: KeyCode, term: &mut DefaultTerminal) -> io::Result<bool> {
        let last = self.len().saturating_sub(1);
        // while git is busy, only looking around is allowed
        if let Some(job) = &self.job {
            let looking = matches!(code, KeyCode::Char('j' | 'k' | 'g' | 'G' | 'J' | 'K' | '1' | '2' | '3' | '?')
                | KeyCode::Char('o') | KeyCode::Down | KeyCode::Up | KeyCode::PageDown | KeyCode::PageUp | KeyCode::Tab);
            if !looking {
                self.message = (format!("wait for {} (ctrl-c quits anyway)", job.name), true);
                return Ok(true);
            }
        }
        if let Some(what) = self.unfinished
            && matches!(code, KeyCode::Char('c' | 'Q' | 'C' | 'u' | 't' | 'T' | 's' | 'P'))
        {
            self.message = (format!("finish the {what} first: enter continues, X aborts"), true);
            return Ok(true);
        }
        match code {
            KeyCode::Char('q') | KeyCode::Esc => return Ok(false),
            KeyCode::Enter if self.tab == Tab::Files && self.unfinished.is_some() => self.resume(),
            KeyCode::Char('X') if self.unfinished.is_some() => self.mode = Mode::Confirm(Ask::Abort),
            KeyCode::Char('i') if self.tab == Tab::Files => self.ignore(),
            KeyCode::Char('o') => self.browse(),
            KeyCode::Char('T') => self.ask_release(),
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
            KeyCode::Char('/') => self.mode = Mode::Find(String::new()),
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
            KeyCode::Char('p') => self.push(),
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
            KeyCode::Char('c' | 'Q') => {
                if self.tab != Tab::Files {
                    self.show(Tab::Files);
                }
                self.then_push = code == KeyCode::Char('Q');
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
