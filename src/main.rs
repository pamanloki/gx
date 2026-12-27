mod accounts;
mod app;
mod git;
mod hint;
mod job;
mod release;
mod suggest;
mod view;

use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{self, Event, KeyEventKind};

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
        Some("-h" | "--help") => println!("gx [dir]   open the git browser\naccounts: {}", accounts::path().display()),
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
