// A stand-in for `vam-app` that tries what the core must not be able to do, and says how each try
// ended. The tests build it static, as the real core is: the locks hide shared libraries.
// Not a module of the crate.

use std::fs::{self, File, OpenOptions};
use std::io::{Error, Read, Seek, SeekFrom, Write};
use std::os::unix::process::CommandExt;

extern "C" {
    fn getuid() -> u32;
    fn getgid() -> u32;
    fn getgroups(size: i32, list: *mut u32) -> i32;
    fn fcntl(fd: i32, command: i32, ...) -> i32;
    fn signal(number: i32, handler: usize) -> usize;
    fn syscall(number: i64, ...) -> i64;
}

const SIGXFSZ: i32 = 25;
const SIG_IGN: usize = 1;
const F_GETFD: i32 = 1;

fn how<T>(tried: Result<T, Error>) -> String {
    match tried {
        Ok(_) => "ok".into(),
        Err(e) => e.raw_os_error().map_or_else(|| e.to_string(), |n| n.to_string()),
    }
}

/// The texts between the marks `open` and `close`.
fn marked<'a>(input: &'a str, open: &str, close: &str) -> Vec<&'a str> {
    input
        .split(open)
        .skip(1)
        .filter_map(|rest| rest.split_once(close).map(|(found, _)| found))
        .collect()
}

fn text(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c < ' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out + "\""
}

/// A JSON string's text, as far as the marks need it.
fn unescaped(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some(next) => out.push(next),
                None => {}
            },
            c => out.push(c),
        }
    }
    out
}

/// The answer that the files give for this request, so that a test can say what the core says:
/// `ANSWER check {..}##`, `ANSWER prepare {..}##`, `ANSWER press:add {..}##` or for any button
/// `ANSWER press {..}##`. In place of the JSON, `SLEEP` never answers and `EXIT 7` ends with 7.
fn given(input: &str) -> Option<String> {
    let value = |name: &str| marked(input, &format!("\"{name}\":\""), "\"").first().copied();
    let kind = value("kind")?;
    let action = value("action").map(|action| format!("{kind}:{action}"));
    action
        .into_iter()
        .chain([kind.to_string()])
        .find_map(|key| {
            let found = marked(input, &format!("ANSWER {key} "), "##");
            found.first().map(|answer| unescaped(answer))
        })
}

/// Writes one byte as the last of a file of `mib` MiB.
fn grow(file: &str, mib: u64) -> Result<(), Error> {
    let mut file = File::create(file)?;
    file.seek(SeekFrom::Start(mib * 1024 * 1024 - 1))?;
    file.write_all(b"x")
}

fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).unwrap();
    let data = marked(&input, "\"data_folder\":\"", "\"").first().copied();
    // Only a trial has one; it is empty when the guest made no folder.
    let copy = marked(&input, "\"copy_folder\":\"", "\"").first().copied();
    let in_copy = copy.filter(|folder| !folder.is_empty());

    if let Some(answer) = given(&input) {
        if answer == "SLEEP" {
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
        if let Some(code) = answer.strip_prefix("EXIT ") {
            std::process::exit(code.parse().unwrap());
        }
        print!("{answer}");
        return;
    }
    if input.contains("SLEEP") {
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
    if input.contains("HANG") {
        // Its own number, so that a test can see it end: it can't start a child. A trial can't
        // write in the data folder.
        let scratch = in_copy.or(data).unwrap();
        fs::write(format!("{scratch}/pid"), std::process::id().to_string()).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
    if input.contains("CRASH") {
        fs::write(format!("{}/copy.db", in_copy.unwrap()), "rows").unwrap();
        std::process::abort();
    }
    if input.contains("FLOOD") {
        let flood = vec![b'x'; 400 * 1024];
        let _ = std::io::stdout().write_all(&flood);
        return;
    }

    let mut found: Vec<(String, String)> = Vec::new();
    let mut note = |name: &str, what: String| found.push((name.to_string(), what));
    for path in marked(&input, "@@", "##") {
        let read = match fs::metadata(path) {
            Ok(meta) if meta.is_dir() => how(fs::read_dir(path)),
            _ => how(File::open(path)),
        };
        note(&format!("read {path}"), read);
        note(
            &format!("write {path}"),
            how(OpenOptions::new().append(true).open(path)),
        );
    }
    note("env", std::env::vars_os().count().to_string());
    // SAFETY: plain calls without pointers, but for a list of length 0.
    unsafe {
        note("uid", getuid().to_string());
        note("gid", getgid().to_string());
        note("groups", getgroups(0, std::ptr::null_mut()).to_string());
        let open: Vec<String> = (3..1024)
            .filter(|&fd| fcntl(fd, F_GETFD) >= 0)
            .map(|fd| fd.to_string())
            .collect();
        note("descriptors", open.join(","));
    }
    for address in marked(&input, "%%", "##") {
        note("tcp", how(std::net::TcpStream::connect(address)));
    }
    note("tcp bind", how(std::net::TcpListener::bind("127.0.0.1:0")));
    note("unix", how(std::os::unix::net::UnixDatagram::unbound()));
    note("tmp", how(File::create("/tmp/vam-core-stand-in-was-here")));
    note("urandom", how(File::open("/dev/urandom").and_then(|mut f| {
        f.read_exact(&mut [0; 4])
    })));
    // In its own place, so that it is Landlock that answers, and in a new process.
    let mut other = std::process::Command::new("/bin/true");
    note("other program", how(Err::<(), _>(other.exec())));
    note("new process", how(other.spawn()));
    note("thread", how(std::thread::Builder::new().spawn(|| {}).map(|t| t.join())));
    // `!!name number a b c##` is a system call, to see how it ends.
    for call in marked(&input, "!!", "##") {
        let mut parts = call.split_whitespace();
        let name = parts.next().unwrap();
        let n: Vec<i64> = parts.map(|part| part.parse().unwrap()).collect();
        let arg = |i: usize| n.get(i).copied().unwrap_or(0);
        // SAFETY: the tests give numbers that hand the kernel no memory of this program.
        let ended = unsafe { syscall(n[0], arg(1), arg(2), arg(3), arg(4), arg(5)) };
        let ended = if ended < 0 { Err(Error::last_os_error()) } else { Ok(()) };
        note(name, how(ended));
    }
    for path in marked(&input, "^^", "##") {
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o700);
        note(&format!("chmod {path}"), how(fs::set_permissions(path, mode)));
    }
    let mut memory: Vec<u8> = Vec::new();
    let taken = memory.try_reserve_exact(300 * 1024 * 1024).is_ok();
    note("300 MiB of memory", if taken { "ok" } else { "refused" }.into());

    if let Some(data) = data {
        note("data folder", data.to_string());
        note("list data", how(fs::read_dir(data)));
        let file = format!("{data}/app.db");
        note("read data", how(File::open(&file)));
        note(
            "write data",
            how(OpenOptions::new().append(true).open(&file)),
        );
        note("truncate data", how(OpenOptions::new().write(true).truncate(true).open(&file)));
        let new = format!("{data}/app.db-journal");
        note("create in data", how(File::create(&new)));
        note("remove in data", how(fs::remove_file(&new)));
        note("folder in data", how(fs::create_dir(format!("{data}/sub"))));
        // SAFETY: ignoring a signal. A file that is too large then gives an error.
        unsafe { signal(SIGXFSZ, SIG_IGN) };
        let big = format!("{data}/big");
        note("101 MiB", how(grow(&big, 101)));
        note("257 MiB", how(grow(&big, 257)));
        let _ = fs::remove_file(&big);
    }

    if let Some(copy) = copy {
        note("copy folder", copy.to_string());
    }
    if let Some(copy) = in_copy {
        note("list copy", how(fs::read_dir(copy)));
        let file = format!("{copy}/copy.db");
        note("create in copy", how(File::create(&file)));
        note("write copy", how(fs::write(&file, "rows")));
        note("read copy", how(fs::read(&file)));
        note("truncate copy", how(OpenOptions::new().write(true).truncate(true).open(&file)));
        if let Some(data) = data {
            note("move to data", how(fs::rename(&file, format!("{data}/moved"))));
        }
        note("remove in copy", how(fs::remove_file(&file)));
        note("folder in copy", how(fs::create_dir(format!("{copy}/sub"))));
        // SAFETY: ignoring a signal. A file that is too large then gives an error.
        unsafe { signal(SIGXFSZ, SIG_IGN) };
        let big = format!("{copy}/big");
        note("101 MiB in copy", how(grow(&big, 101)));
        note("257 MiB in copy", how(grow(&big, 257)));
        // Left there: the guest removes the folder with what is in it.
        fs::write(format!("{copy}/left"), "rows").ok();
    }

    let state: Vec<String> = found
        .iter()
        .map(|(name, what)| format!("{}:{}", text(name), text(what)))
        .collect();
    print!(
        "{{\"ok\":true,\"result\":{{\"message\":\"probed\"}},\"state\":{{{}}}}}",
        state.join(",")
    );
}
