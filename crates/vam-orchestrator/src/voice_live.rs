//! One live voice connection: sound from the app to the provider, words back
//! (`spec/features/voice-input/4-hear-live.md`).
//!
//! One task does it all and waits on the app, the provider and the clock. Nothing is queued
//! without a bound: while the provider does not take a piece, the app's next one is not read.
//! Sound and words are in memory only while the connection is open, and in no log (VI-R417).

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use bytes::Bytes;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use secrecy::SecretString;
use serde_json::{json, Value};
use tokio::sync::watch;
use tokio::time::{sleep_until, timeout_at, Instant};
use vam_inference::voice::live::{self, LiveReceiver, LiveSender, Part, Words};
use vam_inference::voice::HearFailure;

use crate::api::log_voice_failure;
use crate::catalog::unix_timestamp;
use crate::error::OrchestratorError;
use crate::model_records::ModelRow;
use crate::stream::StillValid;
use crate::voice_use::{HearingStart, LiveLimit, LiveRow};
use crate::workflow::SqliteWorkflowStore;

/// The largest message read from an app. A piece of sound is far smaller.
pub(crate) const MAX_MESSAGE_BYTES: usize = 1024 * 1024;
/// The largest piece of sound.
const MAX_PIECE_BYTES: usize = 65_536;
/// How much sound is kept while the provider's connection opens.
const MAX_EARLY_BYTES: usize = 1024 * 1024;
/// 16,000 samples of two bytes.
const BYTES_PER_SECOND: i64 = 32_000;
/// People who may speak on this server at once.
const PLACES: usize = 20;
/// How long after a dropped live call its seconds are forgiven to a recording (VI-R420).
const LOST_CALL_SECONDS: i64 = 600;

const CLOSE_DONE: u16 = 1000;
const CLOSE_ERROR: u16 = 1011;

/// Every wait of a connection.
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    /// For the provider to open.
    pub connect: Duration,
    /// For the other side to take a message.
    pub send: Duration,
    /// Without sound from the app.
    pub no_sound: Duration,
    /// For the provider's last words after the end of the sound.
    pub finish: Duration,
    /// For everything from `ready` to the end of the sound.
    pub total: Duration,
    /// Between two looks at the sign-in.
    pub sign_in: Duration,
    /// Between two `text` messages.
    pub text: Duration,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            connect: Duration::from_secs(10),
            send: Duration::from_secs(10),
            no_sound: Duration::from_secs(10),
            finish: Duration::from_secs(15),
            total: Duration::from_secs(330),
            sign_in: Duration::from_secs(15),
            text: Duration::from_millis(100),
        }
    }
}

/// Who is speaking now. In memory only.
pub struct LiveCalls {
    held: Mutex<Held>,
    ending: watch::Sender<bool>,
}

#[derive(Default)]
struct Held {
    clock: Clock,
    /// The people with an open connection, each with its row once it has one.
    open: HashMap<String, Option<i64>>,
    /// Of each person the last connection with sound when it ended without `done`, or when the app
    /// did not confirm that: its row and when.
    lost: HashMap<String, (i64, i64)>,
}

impl Default for LiveCalls {
    fn default() -> Self {
        Self {
            held: Mutex::default(),
            ending: watch::Sender::new(false),
        }
    }
}

impl LiveCalls {
    fn held(&self) -> MutexGuard<'_, Held> {
        // Every change is one step, so a panic elsewhere leaves nothing half done.
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn clock(&self) -> Clock {
        self.held().clock
    }

    /// Shorter waits. For tests only: no route, setting or environment variable reaches it.
    #[doc(hidden)]
    pub fn set_clock_for_tests(&self, clock: Clock) {
        self.held().clock = clock;
    }

    /// Turns true when the server shuts down. The connection keeps this until it is gone.
    pub(crate) fn ending(&self) -> watch::Receiver<bool> {
        self.ending.subscribe()
    }

    /// Ends every open connection and saves its seconds, within a second (VI-R411).
    pub async fn end_all(&self) {
        self.ending.send_replace(true);
        let gone = tokio::time::timeout(Duration::from_secs(1), self.ending.closed()).await;
        if gone.is_err() {
            tracing::warn!("some apps did not answer the end of their live voice connection");
        }
    }

    /// Runs `begin` for a recording with the rows that don't count for its day limit: the open
    /// live connection of the same person, and the last one when it was lost. The lost one is
    /// forgiven to one recording that is let through (VI-R420).
    pub(crate) fn excusing(
        &self,
        user: &str,
        now: i64,
        begin: impl FnOnce([Option<i64>; 2]) -> Result<HearingStart, OrchestratorError>,
    ) -> Result<HearingStart, OrchestratorError> {
        // Held all the way, as in `Place::begin`: the row of a live call that begins now is either
        // not there yet or known here.
        let mut held = self.held();
        held.lost
            .retain(|_, (_, ended)| now - *ended < LOST_CALL_SECONDS);
        let open = held.open.get(user).copied().flatten();
        let lost = held.lost.get(user).map(|(row, _)| *row);
        let start = begin([open, lost])?;
        if matches!(start, HearingStart::Counted(_)) {
            held.lost.remove(user);
        }
        Ok(start)
    }

    /// The app got the last words of the call `row`, so nothing was lost.
    fn delivered(&self, user: &str, row: i64) {
        let mut held = self.held();
        if held.lost.get(user).is_some_and(|(lost, _)| *lost == row) {
            held.lost.remove(user);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NoPlace {
    AlreadyOpen,
    ServerFull,
}

/// A person's place among the live connections, and later the row that counts the call. Dropping
/// it, also in a panic, saves the row and then gives the place back.
pub(crate) struct Place {
    store: Arc<SqliteWorkflowStore>,
    user: String,
    row: Option<(i64, ModelRow)>,
    /// Bytes of sound given to the provider.
    sent: i64,
    tokens: Option<(i64, i64)>,
    provider_failed: bool,
}

pub(crate) fn take_place(store: &Arc<SqliteWorkflowStore>, user: &str) -> Result<Place, NoPlace> {
    let mut held = store.live_calls.held();
    if held.open.contains_key(user) {
        return Err(NoPlace::AlreadyOpen);
    }
    if held.open.len() >= PLACES {
        return Err(NoPlace::ServerFull);
    }
    held.open.insert(user.to_string(), None);
    Ok(Place {
        store: store.clone(),
        user: user.to_string(),
        row: None,
        sent: 0,
        tokens: None,
        provider_failed: false,
    })
}

impl Place {
    /// Checks the limits and counts the call. When it may not begin, the place is given back.
    pub(crate) fn begin(
        mut self,
        record: ModelRow,
        key: Option<SecretString>,
        now: i64,
    ) -> Result<Result<Call, LiveLimit>, OrchestratorError> {
        let store = self.store.clone();
        let mut held = store.live_calls.held();
        let start = store.begin_live(&self.user, &record, now);
        if let Ok(Ok(LiveRow { row, .. })) = start {
            held.open.insert(self.user.clone(), Some(row));
        }
        // Dropping the place takes the lock again.
        drop(held);
        let LiveRow { row, max_seconds } = match start? {
            Ok(row) => row,
            Err(limit) => return Ok(Err(limit)),
        };
        self.row = Some((row, record.clone()));
        Ok(Ok(Call {
            place: self,
            record,
            key,
            max_seconds,
        }))
    }

    fn seconds(&self) -> i64 {
        (self.sent + BYTES_PER_SECOND - 1) / BYTES_PER_SECOND
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let row = self.row.take();
        if let Some((row, record)) = &row {
            let ok = self.sent > 0 && !self.provider_failed;
            let saved = (self.store).end_live(*row, record, self.seconds(), self.tokens, ok);
            if let Err(error) = saved {
                tracing::error!(model_id = %record.id, %error, "the count of a live voice call was not saved");
            }
        }
        let mut held = self.store.live_calls.held();
        held.open.remove(&self.user);
        // Lost until the app got its last words. A call without sound lost nothing, and must not
        // take the place of one that did.
        if let (Some((row, _)), true) = (row, self.sent > 0) {
            let lost = (row, unix_timestamp());
            held.lost.insert(std::mem::take(&mut self.user), lost);
        }
    }
}

/// A connection that passed every check.
pub(crate) struct Call {
    place: Place,
    record: ModelRow,
    key: Option<SecretString>,
    max_seconds: i64,
}

/// An `error` message.
#[derive(Debug)]
pub(crate) struct Refusal {
    pub code: &'static str,
    pub message: String,
    pub retry_after: Option<u64>,
}

impl Refusal {
    pub(crate) fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            retry_after: None,
        }
    }

    pub(crate) fn unavailable() -> Self {
        Self::new("voice_unavailable", "Voice is not available right now.")
    }

    fn bad_message() -> Self {
        Self::new("bad_message", "VAM could not read what the app sent.")
    }

    fn to_json(&self) -> Value {
        let mut error = json!({
            "type": "error", "code": self.code, "message": self.message,
        });
        if let Some(seconds) = self.retry_after {
            error["retryAfterSeconds"] = seconds.into();
        }
        error
    }
}

/// Why a connection ends.
enum End {
    /// With all words.
    Done(String),
    Refused(Refusal),
    ProviderFailed(HearFailure),
    /// The app closed, went away, or takes nothing any more.
    AppGone,
}

impl From<HearFailure> for End {
    fn from(failure: HearFailure) -> Self {
        Self::ProviderFailed(failure)
    }
}

/// Something the app sent.
enum FromApp {
    Sound(Bytes),
    Stop,
    /// A ping or the like, which the library answers.
    Nothing,
}

type AppReader = SplitStream<WebSocket>;
type AppWriter = SplitSink<WebSocket, Message>;

/// The next message of the app. Can be dropped and called again.
async fn next_from(app: &mut AppReader) -> Result<FromApp, End> {
    match app.next().await {
        None | Some(Ok(Message::Close(_))) => Err(End::AppGone),
        Some(Ok(Message::Ping(_) | Message::Pong(_))) => Ok(FromApp::Nothing),
        Some(Ok(Message::Binary(piece)))
            if (2..=MAX_PIECE_BYTES).contains(&piece.len()) && piece.len() % 2 == 0 =>
        {
            Ok(FromApp::Sound(piece))
        }
        Some(Ok(Message::Text(text)))
            if serde_json::from_str::<Value>(&text).is_ok_and(|m| m["type"] == "stop") =>
        {
            Ok(FromApp::Stop)
        }
        // Also one that is too large or not even WebSocket. An app that is gone in fact does not
        // get the answer, and nothing else differs.
        Some(_) => Err(End::Refused(Refusal::bad_message())),
    }
}

/// Waits for `deadline`, or for ever without one.
async fn at(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

async fn told(ending: &mut watch::Receiver<bool>) {
    // The sender lives in the store, which the connection holds.
    if ending.wait_for(|ending| *ending).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Runs an admitted call to its end (VI-R408 to VI-R416).
pub(crate) async fn run(
    socket: WebSocket,
    call: Call,
    mut signed_in: StillValid,
    mut ending: watch::Receiver<bool>,
) {
    let Call {
        mut place,
        record,
        key,
        max_seconds,
    } = call;
    let clock = place.store.live_calls.clock();
    let (mut writer, mut reader) = socket.split();
    let end = tokio::select! {
        end = converse(
            &mut writer, &mut reader, &mut place, &record, key, max_seconds, &mut signed_in, &clock,
        ) => end,
        () = told(&mut ending) => End::Refused(Refusal::unavailable()),
    };
    // The provider's connection is closed here, as it went with `converse`.
    let (last, code) = match end {
        End::Done(text) => {
            let done = json!({ "type": "done", "text": text, "seconds": place.seconds() });
            (done, CLOSE_DONE)
        }
        End::Refused(refusal) => (refusal.to_json(), CLOSE_ERROR),
        End::ProviderFailed(failure) => {
            place.provider_failed = true;
            log_voice_failure(&record, &failure);
            let code = match failure {
                HearFailure::TooSlow => "voice_too_slow",
                _ => "voice_provider_failed",
            };
            let refusal = Refusal::new(code, failure.message(&record.provider));
            (refusal.to_json(), CLOSE_ERROR)
        }
        End::AppGone => return,
    };
    // Counted before the app hears of the end, so it may start again at once.
    let (store, user) = (place.store.clone(), place.user.clone());
    let row = place.row.as_ref().map(|(row, _)| *row);
    drop(place);
    let answered = close(&mut writer, &mut reader, last, code, &clock).await;
    if let (true, CLOSE_DONE, Some(row)) = (answered, code, row) {
        store.live_calls.delivered(&user, row);
    }
}

/// Sends the only message of a connection that was not admitted.
pub(crate) async fn refuse(socket: WebSocket, refusal: Refusal, clock: &Clock) {
    let (mut writer, mut reader) = socket.split();
    let error = refusal.to_json();
    close(&mut writer, &mut reader, error, CLOSE_ERROR, clock).await;
}

/// Sends the last message and closes, and waits for the app to close too, else its side may lose
/// the message. True when the app answered the close, so it has the message.
async fn close(
    writer: &mut AppWriter,
    reader: &mut AppReader,
    last: Value,
    code: u16,
    clock: &Clock,
) -> bool {
    let frame = CloseFrame {
        code,
        reason: "".into(),
    };
    let sent = timeout_at(Instant::now() + clock.send, async {
        writer.feed(Message::Text(last.to_string().into())).await?;
        writer.send(Message::Close(Some(frame))).await
    });
    if !matches!(sent.await, Ok(Ok(()))) {
        return false;
    }
    let answered = async {
        while let Some(Ok(message)) = reader.next().await {
            if matches!(message, Message::Close(_)) {
                return true;
            }
        }
        false
    };
    timeout_at(Instant::now() + clock.send, answered)
        .await
        .unwrap_or(false)
}

/// What the app sent while the provider's connection opened.
#[derive(Default)]
struct Early {
    sound: VecDeque<Bytes>,
    stop: bool,
}

/// Opens the provider's connection and keeps what the app sends meanwhile (VI-R408).
async fn open_provider(
    reader: &mut AppReader,
    place: &Place,
    record: &ModelRow,
    key: Option<SecretString>,
    clock: &Clock,
) -> Result<(LiveSender, LiveReceiver, Early), End> {
    let mut early = Early::default();
    let mut kept = 0;
    let target = place.store.voice_target();
    let deadline = Instant::now() + clock.connect;
    let opening = live::open(&target, &record.provider, &record.model_name, key.as_ref());
    let mut opening = std::pin::pin!(timeout_at(deadline, opening));
    loop {
        tokio::select! {
            opened = &mut opening => {
                let (sender, receiver) = opened.map_err(|_| HearFailure::TooSlow)??;
                return Ok((sender, receiver, early));
            }
            message = next_from(reader), if kept < MAX_EARLY_BYTES => match message {
                Err(End::Refused(_)) if early.stop => {}
                Err(end) => return Err(end),
                Ok(FromApp::Sound(piece)) if !early.stop => {
                    kept += piece.len();
                    early.sound.push_back(piece);
                }
                Ok(FromApp::Stop) if kept == 0 => return Err(End::Done(String::new())),
                Ok(FromApp::Stop) => early.stop = true,
                Ok(_) => {}
            },
        }
    }
}

/// The conversation, which has always one end. Dropping it drops the provider's connection.
#[allow(clippy::too_many_arguments)]
async fn converse(
    writer: &mut AppWriter,
    reader: &mut AppReader,
    place: &mut Place,
    record: &ModelRow,
    key: Option<SecretString>,
    max_seconds: i64,
    signed_in: &mut StillValid,
    clock: &Clock,
) -> End {
    match try_converse(
        writer,
        reader,
        place,
        record,
        key,
        max_seconds,
        signed_in,
        clock,
    )
    .await
    {
        Ok(end) | Err(end) => end,
    }
}

#[allow(clippy::too_many_arguments)]
async fn try_converse(
    writer: &mut AppWriter,
    reader: &mut AppReader,
    place: &mut Place,
    record: &ModelRow,
    key: Option<SecretString>,
    max_seconds: i64,
    signed_in: &mut StillValid,
    clock: &Clock,
) -> Result<End, End> {
    let mut next_check = Instant::now() + clock.sign_in;
    let (mut provider, mut parts, early) = open_provider(reader, place, record, key, clock).await?;
    let Early {
        sound: mut waiting,
        stop: mut stopping,
    } = early;

    let ready = json!({ "type": "ready", "maxSeconds": max_seconds });
    feed(writer, &ready).await?;
    let most_bytes = max_seconds * BYTES_PER_SECOND;
    let sound_ends = Instant::now() + clock.total;
    let mut silent_at = Instant::now() + clock.no_sound;
    // While set, the other side has not taken everything yet.
    let mut app_busy = Some(Instant::now() + clock.send);
    let mut provider_busy: Option<Instant> = None;
    let mut finish_by: Option<Instant> = None;
    let mut words = Words::default();
    let mut shown = words.shown();
    let mut text_at: Option<Instant> = None;
    let mut last_text = Instant::now() - clock.text;

    loop {
        // One step for the provider, when it has taken the last.
        if provider_busy.is_none() && finish_by.is_none() {
            if let Some(mut piece) = waiting.pop_front() {
                let room = usize::try_from(most_bytes - place.sent).unwrap_or(0);
                piece.truncate(room);
                place.sent += piece.len() as i64;
                if place.sent >= most_bytes {
                    waiting.clear();
                    stopping = true;
                }
                provider.sound(piece).await?;
                provider_busy = Some(Instant::now() + clock.send);
            } else if stopping {
                if place.sent == 0 {
                    return Ok(End::Done(String::new()));
                }
                provider.stop().await?;
                provider_busy = Some(Instant::now() + clock.send);
                finish_by = Some(Instant::now() + clock.finish);
            }
        }
        let quiet = provider_busy.is_none() && waiting.is_empty();
        tokio::select! {
            message = next_from(reader), if quiet => match message {
                // Whatever follows the stop is ignored, except that the app goes away.
                Err(End::Refused(_)) if stopping => {}
                Err(end) => return Err(end),
                Ok(FromApp::Sound(piece)) if !stopping => waiting.push_back(piece),
                Ok(FromApp::Stop) => stopping = true,
                Ok(_) => {}
            },
            taken = provider.flush(), if provider_busy.is_some() => {
                taken?;
                provider_busy = None;
                silent_at = Instant::now() + clock.no_sound;
            }
            () = at(provider_busy) => return Err(HearFailure::Lost.into()),
            part = parts.next() => match part? {
                Part::Finish { text, tokens } => {
                    place.tokens = tokens;
                    if !text.is_empty() {
                        return Ok(End::Done(text));
                    }
                    let (text, tail) = words.shown();
                    return Ok(End::Done(format!("{text}{tail}").trim().to_string()));
                }
                Part::Words(part) => {
                    words.apply(part);
                    text_at = (words.shown() != shown).then_some(last_text + clock.text);
                }
            },
            () = at(text_at), if app_busy.is_none() => {
                shown = words.shown();
                feed(writer, &json!({ "type": "text", "text": shown.0, "tail": shown.1 })).await?;
                app_busy = Some(Instant::now() + clock.send);
                last_text = Instant::now();
                text_at = None;
            }
            taken = writer.flush(), if app_busy.is_some() => {
                taken.map_err(|_| End::AppGone)?;
                app_busy = None;
            }
            () = at(app_busy) => return Err(End::AppGone),
            () = sleep_until(silent_at), if quiet && !stopping => {
                return Err(End::Refused(Refusal::new(
                    "no_sound",
                    "No sound arrived for 10 seconds.",
                )));
            }
            () = sleep_until(sound_ends), if !stopping => {
                waiting.clear();
                stopping = true;
            }
            () = at(finish_by) => return Err(HearFailure::TooSlow.into()),
            () = sleep_until(next_check) => {
                if !signed_in() {
                    return Err(End::Refused(Refusal::new(
                        "signed_out",
                        "You are no longer signed in.",
                    )));
                }
                next_check = Instant::now() + clock.sign_in;
            }
        }
    }
}

/// Gives the app a message. The caller has seen the last one taken, so this does not wait.
async fn feed(writer: &mut AppWriter, message: &Value) -> Result<(), End> {
    let message = Message::Text(message.to_string().into());
    writer.feed(message).await.map_err(|_| End::AppGone)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_call_is_forgiven_once_and_for_ten_minutes() {
        let calls = LiveCalls::default();
        calls.held().lost.insert("ada".into(), (7, 1_000));
        let excused = |user: &str, now: i64, start: HearingStart| {
            let mut got = None;
            let begin = |rows| {
                got = Some(rows);
                Ok(start)
            };
            calls.excusing(user, now, begin).unwrap();
            got.unwrap()
        };
        let through = HearingStart::Counted(9);
        let refused = HearingStart::MinuteLimit { retry_after: 1 };
        assert_eq!(excused("bob", 1_001, through), [None, None]);
        assert_eq!(excused("ada", 1_001, refused), [None, Some(7)]);
        assert_eq!(excused("ada", 1_599, through), [None, Some(7)]);
        assert_eq!(excused("ada", 1_599, through), [None, None]);
        calls.held().lost.insert("ada".into(), (8, 1_000));
        calls.held().open.insert("ada".into(), Some(10));
        assert_eq!(excused("ada", 1_600, through), [Some(10), None]);
    }

    #[test]
    fn places_are_taken_once_and_always_given_back() {
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        let take = |user: &str| take_place(&store, user);
        let ada = take("ada").ok().unwrap();
        assert_eq!(take("ada").err(), Some(NoPlace::AlreadyOpen));
        let mut others: Vec<Place> = (1..PLACES)
            .map(|n| take(&format!("user-{n}")).ok().unwrap())
            .collect();
        // The 21st, also for one who is already there.
        assert_eq!(take("zoe").err(), Some(NoPlace::ServerFull));
        assert_eq!(take("ada").err(), Some(NoPlace::AlreadyOpen));
        others.pop();
        let zoe = take("zoe").ok().unwrap();
        assert_eq!(take("yan").err(), Some(NoPlace::ServerFull));
        // Given back also by a panic.
        let panicked = std::thread::spawn(move || {
            let _zoe = zoe;
            panic!("on purpose");
        });
        assert!(panicked.join().is_err());
        drop(take("yan").ok().unwrap());
        drop(ada);
        drop(take("ada").ok().unwrap());
        // Two at once can't both get the last place.
        others.push(take("ada").ok().unwrap());
        let gate = Arc::new(std::sync::Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|n| {
                let (store, gate) = (store.clone(), gate.clone());
                std::thread::spawn(move || {
                    gate.wait();
                    take_place(&store, &format!("new-{n}")).ok()
                })
            })
            .collect();
        let got: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(got.iter().flatten().count(), 1);
        drop((others, got));
        assert!(store.live_calls.held().open.is_empty());
        // Without a row nothing was lost.
        assert!(store.live_calls.held().lost.is_empty());
    }
}
