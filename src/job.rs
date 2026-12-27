//! A git command in the background, with its output streamed line by line.

use std::io::{self, BufReader, Read};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;
use std::time::Instant;

enum Update {
    /// a line, and whether it ended in '\\r' (the next one overwrites it)
    Line(String, bool),
    Done(bool),
}

pub struct Job {
    pub name: String,
    pub started: Instant,
    pub lines: Vec<String>,
    overwrite: bool,
    updates: Receiver<Update>,
}

/// git separates progress updates with '\\r' and ordinary lines with '\\n'.
fn stream(source: impl Read, tx: &Sender<Update>) {
    let mut line = Vec::new();
    for byte in BufReader::new(source).bytes() {
        let Ok(byte) = byte else { break };
        if byte != b'\n' && byte != b'\r' {
            line.push(byte);
        } else if !line.is_empty() {
            let text = String::from_utf8_lossy(&line).into_owned();
            let _ = tx.send(Update::Line(text, byte == b'\r'));
            line.clear();
        }
    }
    if !line.is_empty() {
        let _ = tx.send(Update::Line(String::from_utf8_lossy(&line).into_owned(), false));
    }
}

impl Job {
    pub fn start(name: &str, mut cmd: Command) -> io::Result<Job> {
        let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let (out, err) = (child.stdout.take(), child.stderr.take());
        let (tx, updates) = mpsc::channel();
        thread::spawn(move || {
            let tx_out = tx.clone();
            let reader = out.map(|o| thread::spawn(move || stream(o, &tx_out)));
            if let Some(err) = err {
                stream(err, &tx);
            }
            if let Some(reader) = reader {
                let _ = reader.join();
            }
            let _ = tx.send(Update::Done(child.wait().is_ok_and(|s| s.success())));
        });
        Ok(Job { name: name.into(), started: Instant::now(), lines: Vec::new(), overwrite: false, updates })
    }

    /// Collect new output. Returns Some(success) once git has finished.
    pub fn poll(&mut self) -> Option<bool> {
        loop {
            match self.updates.try_recv() {
                Ok(Update::Line(text, overwrite)) => {
                    if self.overwrite {
                        self.lines.pop();
                    }
                    self.lines.push(text);
                    self.overwrite = overwrite;
                    if self.lines.len() > 200 {
                        self.lines.remove(0);
                    }
                }
                Ok(Update::Done(ok)) => return Some(ok),
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => return Some(false),
            }
        }
    }

    /// Percentage of the step git is on, if the latest line has one.
    pub fn percent(&self) -> Option<u16> {
        percent(self.lines.last()?)
    }
}

fn percent(line: &str) -> Option<u16> {
    let (before, _) = line.split_once('%')?;
    before.rsplit(' ').next()?.parse().ok().filter(|p| *p <= 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress() {
        assert_eq!(percent("Writing objects:  45% (9/20)"), Some(45));
        assert_eq!(percent("remote: Resolving deltas: 100% (1/1)"), Some(100));
        assert_eq!(percent("To github.com:a/b"), None);
    }
}
