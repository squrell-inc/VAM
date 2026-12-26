//! An empty machine beside a pretend storage, and somebody at its terminal, for tests.

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use secrecy::SecretString;
use vam_e2e::object_storage::ObjectStorage;
use vam_storage::copy_format::RecoveryKey;

use super::ask::{Options, Terminal};
use super::machine::Machine;
use super::{Build, Command, Exit, Halt};
use crate::copies::test_lab::{secret, CopiesLab, BUCKET, FOLDER, PASSWORD};
use crate::data_sets::tests::Root;
use crate::workflow::SqliteWorkflowStore;

type Answer = Box<dyn FnMut(&str) -> Option<String> + Send>;

/// Answers as somebody who wants everything back, unless `other` has another answer.
pub(crate) struct Person {
    pub key: String,
    pub other: Answer,
    pub shown: Arc<Mutex<String>>,
}

impl Person {
    fn answer(&mut self, question: &str) -> io::Result<String> {
        self.shown
            .lock()
            .unwrap()
            .push_str(&format!("{question}\n"));
        if let Some(answer) = (self.other)(question) {
            return Ok(answer);
        }
        let known = [
            ("Storage password", PASSWORD),
            ("Recovery key", &self.key),
            ("Type yes", "yes"),
            ("Type again", "again"),
        ];
        let known = known.iter().find(|(part, _)| question.contains(part));
        Ok(known
            .unwrap_or_else(|| panic!("not expected: {question}"))
            .1
            .into())
    }
}

impl Terminal for Person {
    fn is_there(&self) -> bool {
        true
    }
    fn show(&mut self, text: &str) -> io::Result<()> {
        self.shown.lock().unwrap().push_str(&format!("{text}\n"));
        Ok(())
    }
    fn ask(&mut self, question: &str) -> io::Result<String> {
        self.answer(question)
    }
    fn ask_hidden(&mut self, question: &str) -> io::Result<SecretString> {
        self.answer(question).map(SecretString::new)
    }
}

/// How one run of the command ended.
pub(crate) struct Ran {
    pub done: Result<Exit, Halt>,
    pub shown: String,
}

impl Ran {
    pub fn exit(&self) -> Exit {
        match &self.done {
            Ok(exit) => *exit,
            Err(halt) => halt.exit,
        }
    }

    /// Everything the person read.
    pub fn text(&self) -> String {
        let halt = self.done.as_ref().err().map(|halt| halt.text.as_str());
        format!("{}{}", self.shown, halt.unwrap_or_default())
    }

    #[track_caller]
    pub fn whole(&self) -> &Self {
        assert_eq!(self.exit(), Exit::Whole, "{}", self.text());
        self
    }

    #[track_caller]
    pub fn says(&self, part: &str) -> &Self {
        assert!(
            self.text().contains(part),
            "no {part:?} in:\n{}",
            self.text()
        );
        self
    }
}

pub(crate) struct NewMachine {
    pub root: PathBuf,
    dir: Option<tempfile::TempDir>,
    pub storage: ObjectStorage,
    pub key: RecoveryKey,
    rt: tokio::runtime::Runtime,
}

pub(crate) fn options(storage: &ObjectStorage) -> Options {
    Options {
        endpoint: Some(format!("https://127.0.0.1:{}", storage.port)),
        region: Some("auto".into()),
        bucket: Some(BUCKET.into()),
        folder: Some(FOLDER.into()),
        access_key_id: Some("AK123".into()),
        ..Options::default()
    }
}

impl NewMachine {
    /// Beside the storage of `old`, with the key of its copies.
    pub fn beside(old: &CopiesLab) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build();
        Self {
            root: dir.path().to_path_buf(),
            dir: Some(dir),
            storage: old.storage.clone(),
            key: RecoveryKey::parse(&secret(&old.key)).unwrap(),
            rt: rt.unwrap(),
        }
    }

    /// The same machine and storage, from another process.
    pub fn at(root: &std::path::Path, port: u16, key: &str) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build();
        Self {
            root: root.to_path_buf(),
            dir: None,
            storage: ObjectStorage::elsewhere(port),
            key: RecoveryKey::parse(key).unwrap(),
            rt: rt.unwrap(),
        }
    }

    pub fn machine(&self) -> Machine {
        Machine::new(&self.root.join("vam.db"), &self.root.join("drive9"))
    }

    /// What a start of VAM leaves, with one person who was set up here.
    pub fn with_admin(self, id: &str, name: &str) -> Self {
        let store = SqliteWorkflowStore::open(self.root.join("vam.db")).unwrap();
        let conn = store.connection.lock().unwrap();
        conn.execute(
            "INSERT INTO users (user_id, username, tenant_id, created_at, namespace, role,
                password_hash)
             VALUES (?1, ?2, ?1, 1, 'ns-' || ?1, 'org_admin', 'made-here')",
            [id, name],
        )
        .unwrap();
        drop(conn);
        self
    }

    pub fn restore(&self) -> Ran {
        self.run(|_| (), |_| None)
    }

    pub fn run(
        &self,
        change: impl FnOnce(&mut Command<'_>),
        other: impl FnMut(&str) -> Option<String> + Send + 'static,
    ) -> Ran {
        let shown = Arc::new(Mutex::new(String::new()));
        let mut person = Person {
            key: secret(&self.key),
            other: Box::new(other),
            shown: shown.clone(),
        };
        let build = Build {
            version: env!("CARGO_PKG_VERSION").into(),
            dev: false,
        };
        let handle = self.rt.handle().clone();
        let options = options(&self.storage);
        let mut command = Command::new(self.machine(), options, &mut person, build, handle);
        command.retry_for = Duration::from_millis(200);
        command.retry_every = Duration::from_millis(20);
        // The disk of a test machine may be nearly full.
        command.keep_free = 0;
        change(&mut command);
        let done = command.run();
        let shown = shown.lock().unwrap().clone();
        Ran { done, shown }
    }

    /// The machine as VAM runs on it after the restore.
    pub fn started(mut self) -> CopiesLab {
        let root = Root::Fresh(self.dir.take().unwrap());
        CopiesLab::of_restored(root, self.storage.clone(), &self.key)
    }
}
