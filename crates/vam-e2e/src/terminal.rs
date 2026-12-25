//! A pseudo terminal with a program in it, and somebody who types. For commands that read a secret
//! only from a terminal, like `vamd --restore`.

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a question or the end is waited for.
const WAIT: Duration = Duration::from_secs(90);

/// A terminal, and a program that has it as its own.
pub struct Terminal {
    pub child: Child,
    into: File,
    shown: Arc<Mutex<Vec<u8>>>,
    /// How far of it was read.
    read: usize,
}

impl Terminal {
    pub fn of(mut command: Command) -> Self {
        let (mut ours, mut theirs) = (0, 0);
        // SAFETY: two numbers to fill in, and no name, settings or size.
        let made = unsafe {
            libc::openpty(
                &mut ours,
                &mut theirs,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        assert_eq!(made, 0);
        // SAFETY: both were just opened, and nothing else owns them.
        let (ours, theirs) = unsafe { (File::from_raw_fd(ours), File::from_raw_fd(theirs)) };
        // SAFETY: `fcntl` with plain numbers on a descriptor that is open.
        unsafe { libc::fcntl(ours.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
        command
            .stdin(theirs.try_clone().unwrap())
            .stdout(theirs.try_clone().unwrap())
            .stderr(theirs);
        // SAFETY: only two system calls, both allowed between fork and exec.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                match libc::ioctl(0, libc::TIOCSCTTY as _, 0) {
                    -1 => Err(std::io::Error::last_os_error()),
                    _ => Ok(()),
                }
            });
        }
        let child = command.spawn().unwrap();
        // It holds the other end of the terminal, which has to close with the program.
        drop(command);
        let shown = Arc::new(Mutex::new(Vec::new()));
        let (mut from, all) = (ours.try_clone().unwrap(), shown.clone());
        std::thread::spawn(move || {
            let mut part = [0; 4096];
            while let Ok(n @ 1..) = from.read(&mut part) {
                all.lock().unwrap().extend_from_slice(&part[..n]);
            }
        });
        Self {
            child,
            into: ours,
            shown,
            read: 0,
        }
    }

    /// Everything that was shown so far.
    pub fn text(&self) -> String {
        let shown = self.shown.lock().unwrap();
        String::from_utf8_lossy(&shown).replace('\r', "")
    }

    /// Waits for the question, then types the answer.
    pub fn answer(&mut self, question: &str, answer: &str) {
        let found = self.next_of(&[question]).is_some();
        assert!(found, "no {question:?} in {}", self.text());
        self.type_line(answer);
    }

    /// Waits for one of the questions and says which. `None`: the program ended first.
    pub fn next_of(&mut self, questions: &[&str]) -> Option<usize> {
        let began = Instant::now();
        loop {
            let ended = self.child.try_wait().unwrap().is_some();
            if ended {
                std::thread::sleep(Duration::from_millis(100));
            }
            let text = self.text();
            let found = questions
                .iter()
                .enumerate()
                .filter_map(|(n, q)| Some((text[self.read..].find(q)?, n)))
                .min();
            if let Some((at, n)) = found {
                self.read += at + questions[n].len();
                return Some(n);
            }
            if ended {
                return None;
            }
            assert!(began.elapsed() < WAIT, "none of {questions:?} in {text}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Types a line after the question that was just found.
    pub fn type_line(&mut self, answer: &str) {
        // The question is shown a moment before the terminal stops showing what is typed.
        std::thread::sleep(Duration::from_millis(100));
        self.into.write_all(answer.as_bytes()).unwrap();
        self.into.write_all(b"\n").unwrap();
    }

    /// The exit code, or -1 after a signal, and all that was shown.
    pub fn end(mut self) -> (i32, String) {
        let began = Instant::now();
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            if began.elapsed() > WAIT {
                self.child.kill().unwrap();
                panic!("it doesn't end: {}", self.text());
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        // What was written last may still be on its way.
        std::thread::sleep(Duration::from_millis(100));
        (status.code().unwrap_or(-1), self.text())
    }
}
