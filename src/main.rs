mod accounts;
mod app;
mod gh;
mod git;
mod hint;
mod job;
mod release;
mod safety;
mod suggest;
mod view;

use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{self, Event, KeyEventKind};

/// `gx clone [owner/]repo`: clone over the right account's SSH host.
fn clone(target: &str) -> Option<git::Repo> {
    let list = accounts::load();
    let path = accounts::split_url(target).map_or(target, |u| u.1).trim_end_matches('/').trim_end_matches(".git");
    let (owner, name) = match path.rsplit_once('/') {
        Some((owner, name)) => (owner.to_string(), name),
        None => (list.first()?.name.clone(), path),
    };
    let account = list.iter().find(|a| a.name.eq_ignore_ascii_case(&owner)).or_else(|| list.first())?;
    let url = format!("git@{}:{owner}/{name}.git", account.host);
    let ok = Command::new("git").args(["clone", "--", &url, name]).status().is_ok_and(|s| s.success());
    let repo = ok.then(|| git::Repo::open(Path::new(name))).flatten()?;
    if let Err(e) = accounts::switch(&repo, account) {
        eprintln!("gx: {e}");
    }
    println!("cloned into ./{name}");
    Some(repo)
}

/// Offer to create a repository here. Never by default in the home folder.
fn init(dir: &Path) -> Option<git::Repo> {
    let full = dir.canonicalize().ok()?;
    let home = std::env::var_os("HOME").is_some_and(|h| full == Path::new(&h));
    print!("No git repository here. Create one? {} ", if home { "[y/N]" } else { "[Y/n]" });
    io::stdout().flush().ok()?;
    let mut answer = String::new();
    if io::stdin().read_line(&mut answer).ok()? == 0 {
        return None;
    }
    let yes = match answer.trim() {
        "" => !home,
        a => a.eq_ignore_ascii_case("y"),
    };
    let done = yes && Command::new("git").arg("-C").arg(dir).args(["init", "-q", "-b", "main"]).status().is_ok_and(|s| s.success());
    done.then(|| git::Repo::open(dir)).flatten()
}

fn run(repo: git::Repo, new: bool) -> io::Result<()> {
    let mut app = app::App::new(repo);
    if new {
        app.setup();
    }
    let mut term = ratatui::init();
    let mut refreshed = Instant::now();
    let result = (|| {
        loop {
            app.poll_job();
            app.poll_ci();
            term.draw(|f| view::draw(&mut app, f))?;
            if event::poll(Duration::from_millis(if app.job.is_some() { 100 } else { 500 }))? {
                if let Event::Key(key) = event::read()?
                    && key.kind == KeyEventKind::Press
                    && !app.key(key, &mut term)?
                {
                    return Ok(());
                }
            } else if refreshed.elapsed() > Duration::from_secs(3) && app.mode == app::Mode::Normal && app.job.is_none() {
                // pick up changes made in the editor
                app.refresh();
                refreshed = Instant::now();
            }
        }
    })();
    ratatui::restore();
    result
}

fn main() -> ExitCode {
    let arg = std::env::args().nth(1);
    match arg.as_deref() {
        Some("-V" | "--version") => println!("gx {}", env!("CARGO_PKG_VERSION")),
        Some("-h" | "--help") => println!(
            "gx [dir]                 open the git browser\ngx clone [owner/]repo    clone with the right account, then open it\naccounts: {}",
            accounts::path().display()
        ),
        Some("clone") => {
            let Some(target) = std::env::args().nth(2) else {
                eprintln!("usage: gx clone [owner/]repo");
                return ExitCode::FAILURE;
            };
            let Some(repo) = clone(&target) else {
                return ExitCode::FAILURE;
            };
            if let Err(e) = run(repo, false) {
                eprintln!("gx: {e}");
                return ExitCode::FAILURE;
            }
        }
        dir => {
            let dir = Path::new(dir.unwrap_or("."));
            let found = git::Repo::open(dir);
            let new = found.is_none();
            let Some(repo) = found.or_else(|| init(dir)) else {
                return ExitCode::FAILURE;
            };
            if let Err(e) = run(repo, new) {
                eprintln!("gx: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}
