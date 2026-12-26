use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

use vam_e2e::object_storage::{Fault, ObjectStorage};

use super::*;
use crate::copies::test_lab::{settings_for, stand_in, BUCKET, FOLDER, PASSWORD};
use crate::node_copies::TEST_WITHIN;

fn storage_at(settings: &StorageSettings) -> Storage {
    let there = stand_in(&settings.endpoint);
    let storage = Storage::new(settings, PASSWORD, there).unwrap();
    storage.gives_up_after(Duration::from_millis(1500))
}

fn both() -> (ObjectStorage, Storage) {
    let there = ObjectStorage::start().unwrap();
    let storage = storage_at(&settings_for(&there));
    (there, storage)
}

fn code<T: std::fmt::Debug>(done: Result<T, StorageError>) -> Code {
    done.unwrap_err().code
}

#[tokio::test]
async fn the_test_needs_write_read_list_replace_and_delete() {
    let (there, storage) = both();
    storage.try_out(FOLDER, TEST_WITHIN).await.unwrap();
    assert!(there.objects().is_empty(), "the test file stays");
    let log = there.log();
    let asked = |method: &str| log.iter().filter(|r| r.method == method).count();
    assert!(asked("PUT") == 4 && asked("GET") >= 3 && asked("HEAD") == 2 && asked("DELETE") == 1);

    // Whatever request fails, the test does, with a reason that fits.
    for (at, asked) in log.iter().enumerate() {
        for fault in [
            Fault::Answer(403, "AccessDenied".into()),
            Fault::Answer(500, "InternalError".into()),
            Fault::Silence,
        ] {
            there.clear_log();
            let (counting, named) = (there.clone(), fault.clone());
            there.before(move |_| (counting.log().len() == at + 1).then(|| named.clone()));
            let failed = code(storage.try_out(FOLDER, TEST_WITHIN).await);
            let deleting = asked.method == "DELETE";
            let replacing = asked.method == "PUT" && at > 0;
            let wanted = match &fault {
                Fault::Silence => Code::Unreachable,
                _ if deleting => Code::CantDelete,
                Fault::Answer(403, _) => Code::Refused,
                _ if replacing => Code::NoSafeReplace,
                _ => Code::StorageError,
            };
            assert_eq!(failed, wanted, "request {at}, {fault:?}");
            there.no_hook();
            for name in there.objects().keys() {
                there.remove(name);
            }
        }
    }

    // Every request works, and the storage doesn't do what it says.
    there.ignore_conditions(true);
    assert_eq!(
        code(storage.try_out(FOLDER, TEST_WITHIN).await),
        Code::NoSafeReplace
    );
    assert!(there.objects().is_empty());
    there.ignore_conditions(false);
    // "Not implemented" for a condition is no safe replace either.
    there.before(|r| {
        let conditional = r.headers.contains_key("if-match");
        conditional.then(|| Fault::Answer(501, "NotImplemented".into()))
    });
    assert_eq!(
        code(storage.try_out(FOLDER, TEST_WITHIN).await),
        Code::NoSafeReplace
    );
    // It says "deleted" and keeps the file.
    there.before(|r| (r.method == "DELETE").then(|| Fault::Answer(204, String::new())));
    assert_eq!(
        code(storage.try_out(FOLDER, TEST_WITHIN).await),
        Code::CantDelete
    );
}

#[tokio::test]
async fn a_storage_without_conditions_on_a_first_write_is_refused() {
    let (there, storage) = both();
    // Honours `If-Match` and not `If-None-Match`.
    let other = there.clone();
    there.before(move |r| {
        if r.headers.contains_key("if-none-match") {
            other.place(&format!("{BUCKET}/{}", r.key), &r.body, None);
            return Some(Fault::Answer(200, String::new()));
        }
        None
    });
    assert_eq!(
        code(storage.try_out(FOLDER, TEST_WITHIN).await),
        Code::NoSafeReplace
    );
}

#[tokio::test]
async fn a_redirect_is_never_followed() {
    let (there, storage) = both();
    let elsewhere = ObjectStorage::start().unwrap();
    let to = format!("{}/{BUCKET}/x", elsewhere.base);
    there.before(move |_| Some(Fault::Redirect(to.clone())));
    let new = &Condition::New;
    assert_eq!(
        code(storage.put("x", b"1", None, new).await),
        Code::Redirected
    );
    assert_eq!(code(storage.look("x").await), Code::Redirected);
    assert_eq!(code(storage.read_small("x").await), Code::Redirected);
    assert_eq!(code(storage.list("x").await), Code::Redirected);
    assert_eq!(code(storage.delete("x").await), Code::Redirected);
    assert!(elsewhere.log().is_empty(), "a redirect was followed");
}

/// A server with a certificate that nobody signed.
fn untrusted() -> u16 {
    let own = rcgen::generate_simple_self_signed(["localhost".to_string()]).unwrap();
    let key = rustls_pki_types::PrivatePkcs8KeyDer::from(own.key_pair.serialize_der());
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![own.cert.der().clone()], key.into())
        .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut tls = rustls::ServerConnection::new(config.clone()).unwrap();
            let done = tls.complete_io(&mut stream);
            // Nothing of a request may come after the handshake.
            assert!(done.is_err() || tls.reader().read(&mut [0; 9]).is_err());
        }
    });
    port
}

#[tokio::test]
async fn plain_http_and_bad_certificates_are_refused() {
    let there = ObjectStorage::start().unwrap();
    let mut settings = settings_for(&there);
    let open = |settings: &StorageSettings| {
        let storage = Storage::new(settings, PASSWORD, None).unwrap();
        storage.gives_up_after(Duration::from_secs(5))
    };
    // Plain http is refused by the client itself, whatever the settings say.
    settings.endpoint = there.base.clone();
    assert_eq!(code(open(&settings).look("x").await), Code::Unreachable);
    assert!(there.log().is_empty(), "a request went out in the clear");
    // https to a server that only talks http.
    settings.endpoint = format!("https://127.0.0.1:{}", there.port);
    assert_eq!(code(open(&settings).look("x").await), Code::Unreachable);
    settings.endpoint = format!("https://localhost:{}", untrusted());
    let storage = open(&settings);
    assert_eq!(code(storage.look("x").await), Code::NotTrusted);
    let sent = storage.put("x", b"1", None, &Condition::New).await;
    assert_eq!(code(sent), Code::NotTrusted);
}

/// An address in the settings with a proxy in the environment still goes straight there.
#[test]
fn no_proxy_of_the_environment_is_used() {
    const INSIDE: &str = "VAM_TEST_COPIES_PROXY";
    let rt = tokio::runtime::Runtime::new().unwrap();
    if std::env::var_os(INSIDE).is_some() {
        let (there, storage) = both();
        rt.block_on(storage.try_out(FOLDER, TEST_WITHIN)).unwrap();
        assert!(!there.log().is_empty());
        return;
    }
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", proxy.local_addr().unwrap());
    let mut run = std::process::Command::new(std::env::current_exe().unwrap());
    let name = "copies::storage::tests::no_proxy_of_the_environment_is_used";
    run.args(["--exact", name]).env(INSIDE, "1");
    for name in [
        "http_proxy",
        "HTTP_PROXY",
        "https_proxy",
        "HTTPS_PROXY",
        "ALL_PROXY",
    ] {
        run.env(name, &address);
    }
    run.env_remove("NO_PROXY").env_remove("no_proxy");
    let done = run.output().unwrap();
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stdout)
    );
    proxy.set_nonblocking(true).unwrap();
    assert!(proxy.accept().is_err(), "the proxy was asked");
}

/// A server that reads one request and gives this answer.
fn answers_with(answer: Vec<u8>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let _ = stream.read(&mut [0; 4096]);
            let _ = stream.write_all(&answer);
        }
    });
    port
}

#[tokio::test]
async fn a_storage_error_leaves_only_a_code() {
    let (there, storage) = both();
    let cases = [
        (403, "AccessDenied", Code::Refused),
        (401, "Unauthorized", Code::Refused),
        (403, "RequestTimeTooSkewed", Code::ClockWrong),
        (404, "NoSuchBucket", Code::BucketMissing),
        (400, "AuthorizationHeaderMalformed", Code::WrongRegion),
        (500, "InternalError", Code::StorageError),
        (503, "SlowDown", Code::StorageError),
    ];
    for (status, named, wanted) in cases {
        there.before(move |_| Some(Fault::Answer(status, named.into())));
        let error = storage.read_small("x").await.unwrap_err();
        assert_eq!(error.code, wanted, "{named}");
        assert_eq!(error.storage_code.as_deref(), Some(named));
        let said = format!("{error:?}");
        assert!(!said.contains("secret-looking") && !said.contains("127.0.0.1"));
    }
    // Only up to 64 letters and digits are kept.
    for named in ["", "a b", "<script>", "../x", &"a".repeat(65)] {
        let answer = named.to_string();
        there.before(move |_| Some(Fault::Answer(500, answer.clone())));
        let error = storage.list("x").await.unwrap_err();
        assert_eq!(error, StorageError::of(Code::StorageError), "{named}");
    }

    // Of an endless error only the start is read, and of a cut one what came.
    let mut long =
        b"HTTP/1.1 500 No\r\nContent-Length: 900000000\r\n\r\n<Code>First</Code>".to_vec();
    long.resize(300_000, b' ');
    let mut settings = settings_for(&there);
    settings.endpoint = format!("https://127.0.0.1:{}", answers_with(long));
    let began = Instant::now();
    let error = storage_at(&settings).look_at_error().await;
    assert_eq!(error.code, Code::StorageError);
    assert_eq!(error.storage_code.as_deref(), Some("First"));
    assert!(began.elapsed() < Duration::from_secs(1));
}

impl Storage {
    async fn look_at_error(&self) -> StorageError {
        self.read_small("x").await.unwrap_err()
    }
}

#[tokio::test]
async fn a_storage_that_keeps_old_files_is_noticed() {
    let (there, storage) = both();
    storage.try_out(FOLDER, TEST_WITHIN).await.unwrap();
    assert!(!storage.keeps_old_files());
    there.keep_old_files(true);
    storage.try_out(FOLDER, TEST_WITHIN).await.unwrap();
    assert!(storage.keeps_old_files());
}

#[tokio::test]
async fn a_damaged_upload_is_not_counted() {
    let (there, storage) = both();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("piece");
    let bytes = vec![7; 600_000];
    std::fs::write(&path, &bytes).unwrap();
    let good = content_md5(&bytes);
    let size = bytes.len() as u64;
    storage.put_file("good", &path, size, &good).await.unwrap();
    let look = storage.look("good").await.unwrap().unwrap();
    assert_eq!(look.size, size);
    assert_eq!(there.objects()[&format!("{BUCKET}/good")].bytes, bytes);
    // What arrives isn't what the checksum in the signed request is of.
    let other = content_md5(b"other");
    let sent = storage.put_file("bad", &path, size, &other).await;
    assert_eq!(sent.unwrap_err().storage_code.as_deref(), Some("BadDigest"));
    assert_eq!(storage.look("bad").await.unwrap(), None);
    // The file is shorter than it should be.
    let sent = storage.put_file("short", &path, size + 9, &good).await;
    assert!(sent.is_err());
    assert_eq!(storage.look("short").await.unwrap(), None);
    // Every request that sends something names its checksum, and has it signed.
    for request in there.log().iter().filter(|r| r.method == "PUT") {
        assert!(request.headers.contains_key("content-md5"));
        assert!(request.query["X-Amz-SignedHeaders"].contains("content-md5"));
        assert_eq!(request.query["X-Amz-Expires"], "900");
    }
}

/// Reads a request `part` bytes at a time with a pause in between, and stops for good after `stop`
/// bytes.
fn slow_reader(part: usize, pause: Duration, stop: usize) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let serve = move |mut stream: TcpStream| {
        let (mut read, mut size) = (0, None);
        let mut buffer = vec![0; part];
        loop {
            let n = stream.read(&mut buffer).unwrap_or(0);
            if size.is_none() {
                let head = String::from_utf8_lossy(&buffer[..n]).to_ascii_lowercase();
                let (_, rest) = head.split_once("content-length: ").unwrap();
                let end = head.find("\r\n\r\n").unwrap() + 4;
                let body: usize = rest.split("\r\n").next().unwrap().parse().unwrap();
                size = Some(body + end);
            }
            read += n;
            if Some(read) == size {
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
                return;
            }
            if n == 0 || read >= stop {
                std::thread::sleep(Duration::from_secs(20));
                return;
            }
            std::thread::sleep(pause);
        }
    };
    std::thread::spawn(move || listener.incoming().flatten().for_each(serve));
    port
}

/// A request ends 60 seconds after the last progress, not after a total time (DS-R638).
#[tokio::test]
async fn a_slow_upload_that_moves_is_not_cut() {
    let there = ObjectStorage::start().unwrap();
    let mut settings = settings_for(&there);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("piece");
    let size = 24 << 20;
    std::fs::write(&path, vec![7; size]).unwrap();
    let limit = Duration::from_millis(1000);
    for (stop, fine) in [(usize::MAX, true), (8 << 20, false)] {
        let port = slow_reader(256 << 10, Duration::from_millis(30), stop);
        settings.endpoint = format!("https://127.0.0.1:{port}");
        let storage = storage_at(&settings).gives_up_after(limit);
        let began = Instant::now();
        let sent = storage.put_file("x", &path, size as u64, "AAAA").await;
        if fine {
            sent.unwrap();
            assert!(
                began.elapsed() > 2 * limit,
                "not slow: {:?}",
                began.elapsed()
            );
        } else {
            assert_eq!(code(sent), Code::Unreachable);
            assert!(began.elapsed() < Duration::from_secs(10));
        }
    }
    // A long list too.
    let port = slow_reader(256 << 10, Duration::from_millis(30), usize::MAX);
    settings.endpoint = format!("https://127.0.0.1:{port}");
    let storage = storage_at(&settings).gives_up_after(limit);
    let began = Instant::now();
    let list = vec![7; size];
    let sent = storage.put("x", &list, Some("id"), &Condition::New).await;
    sent.unwrap();
    assert!(began.elapsed() > 2 * limit, "not slow");
}

/// A test that takes too long ends, and its file goes (DS-R602).
#[tokio::test]
async fn a_test_that_takes_too_long_leaves_no_file() {
    let (there, storage) = both();
    there.before(|r| {
        if r.method == "GET" {
            std::thread::sleep(Duration::from_millis(500));
        }
        None
    });
    let done = storage.try_out(FOLDER, Duration::from_millis(300)).await;
    assert_eq!(code(done), Code::Unreachable);
    assert!(there.objects().is_empty(), "{:?}", there.objects().keys());
}

#[tokio::test]
async fn a_long_listing_is_read_to_its_end() {
    let (there, storage) = both();
    there.page_of(7);
    for n in 0..40 {
        there.place(&format!("{BUCKET}/{FOLDER}/a&b {n}/list"), b"x", None);
    }
    there.place(&format!("{BUCKET}/other/list"), b"x", None);
    let prefix = format!("{FOLDER}/");
    assert_eq!(storage.list(&prefix).await.unwrap().len(), 40);
    let folders = storage.folders(&prefix).await.unwrap();
    assert_eq!(folders.len(), 40);
    assert!(folders.contains(&format!("{FOLDER}/a&b 0/")));
    // One page that fails is no shorter listing.
    let counting = there.clone();
    there.clear_log();
    there.before(move |_| (counting.log().len() == 3).then_some(Fault::Silence));
    assert_eq!(code(storage.list(&prefix).await), Code::Unreachable);
    let cut = "<ListBucketResult><IsTruncated>true</IsTruncated></ListBucketResult>";
    assert!(ListPage::parse(cut).is_none());
    assert!(ListPage::parse("<html>a page</html>").is_none());
}
