//! Copies of app data on storage the company owns: locked here, sent there, never opened here.
//!
//! Two rules carry it. VAM can't open what it sent, because it has only the half of the key that
//! locks. And nothing on the storage is replaced or deleted because something is missing, older or
//! damaged here: every reason to delete is a row that a person's delete wrote.
//!
//! Nothing here puts a password, a check code, a signed address, a title, a file name or app data
//! into a log line, an event or an error (DS-R643).
//!
//! Spec: `spec/features/data-sets/6-copies-elsewhere.md`.

pub mod deleting;
pub mod facts;
pub mod line;
pub mod notice;
pub mod records;
pub mod restored;
pub mod round;
pub mod sender;
pub mod sending;
mod set_list;
pub mod storage;
pub mod view;
pub mod watching;

#[cfg(test)]
pub(crate) mod test_lab;
#[cfg(test)]
mod tests;

use rusqlite::Connection;

pub(crate) fn initialize_schema(
    connection: &Connection,
) -> Result<(), crate::error::OrchestratorError> {
    connection.execute_batch(records::SCHEMA)?;
    connection.execute_batch(restored::SCHEMA)?;
    Ok(())
}

/// Why copies can't be made. The words are part of the API; a client treats an unknown one as
/// "no reason given".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Code {
    Unreachable,
    /// The storage's certificate isn't trusted.
    NotTrusted,
    Redirected,
    Refused,
    BucketMissing,
    WrongRegion,
    ClockWrong,
    CantDelete,
    /// The storage replaces a file whatever the condition says (DS-R602).
    NoSafeReplace,
    StorageError,
    PasswordMissing,
    CheckCodeChanged,
    DiskFull,
    /// Someone else wrote a list (DS-R631).
    ListChanged,
    /// The data here is older than the copy (DS-R632).
    DataWentBack,
    DataUnreadable,
    /// VAM lost its own rows (DS-R634, R645).
    RecordsMissing,
    TooLarge,
    NewerInOldCopy,
}

const CODES: &[(Code, &str)] = &[
    (Code::Unreachable, "unreachable"),
    (Code::NotTrusted, "not_trusted"),
    (Code::Redirected, "redirected"),
    (Code::Refused, "refused"),
    (Code::BucketMissing, "bucket_missing"),
    (Code::WrongRegion, "wrong_region"),
    (Code::ClockWrong, "clock_wrong"),
    (Code::CantDelete, "cant_delete"),
    (Code::NoSafeReplace, "no_safe_replace"),
    (Code::StorageError, "storage_error"),
    (Code::PasswordMissing, "password_missing"),
    (Code::CheckCodeChanged, "check_code_changed"),
    (Code::DiskFull, "disk_full"),
    (Code::ListChanged, "list_changed"),
    (Code::DataWentBack, "data_went_back"),
    (Code::DataUnreadable, "data_unreadable"),
    (Code::RecordsMissing, "records_missing"),
    (Code::TooLarge, "too_large"),
    (Code::NewerInOldCopy, "newer_in_old_copy"),
];

impl Code {
    pub fn as_str(self) -> &'static str {
        let named = CODES.iter().find(|(code, _)| *code == self);
        named.map_or("storage_error", |(_, text)| text)
    }

    pub fn parse(text: &str) -> Option<Self> {
        let named = CODES.iter().find(|(_, name)| *name == text);
        named.map(|(code, _)| *code)
    }
}

/// What the sender has just done, for a test that watches or kills it there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Step {
    /// New apps have their folder names on disk.
    FoldersNamed,
    SetListNoted,
    SetListSent,
    SetListConfirmed,
    /// An app's list was looked at.
    ListSeen,
    /// A locked piece is in the work folder.
    PieceWritten,
    PieceNoted,
    PieceSent,
    ListNoted,
    ListSent,
    ListConfirmed,
    PieceDeleted,
    /// The list of an app that goes is deleted.
    AppListDeleted,
    /// One file of a folder that goes is deleted.
    FileDeleted,
    /// A folder that goes is noted as empty.
    FolderGone,
    SetListDeleted,
    /// The note for the machine that this one was restored from is sent.
    NoteSent,
    /// It is known to be there.
    NoteConfirmed,
    /// What the old set has that this machine doesn't is noted.
    OldSetSeen,
    /// It is noted that an app leaves the old set.
    OldAppGoing,
}

impl Step {
    /// What only a machine that was restored does.
    pub const AFTER_RESTORE: [Step; 4] = [
        Step::NoteSent,
        Step::NoteConfirmed,
        Step::OldSetSeen,
        Step::OldAppGoing,
    ];

    pub const ALL: [Step; 16] = [
        Step::FoldersNamed,
        Step::SetListNoted,
        Step::SetListSent,
        Step::SetListConfirmed,
        Step::ListSeen,
        Step::PieceWritten,
        Step::PieceNoted,
        Step::PieceSent,
        Step::ListNoted,
        Step::ListSent,
        Step::ListConfirmed,
        Step::PieceDeleted,
        Step::AppListDeleted,
        Step::FileDeleted,
        Step::FolderGone,
        Step::SetListDeleted,
    ];
}

/// 32 random lower-case hex characters: the name of a set, an app's folder, a piece or a list.
pub(crate) fn random_name() -> String {
    use rand::RngCore;
    let mut bytes = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    vam_storage::copy_format::hex(&bytes)
}

/// Milliseconds as the storage and the API write a time.
pub(crate) fn rfc3339(ms: i64) -> String {
    chrono::DateTime::from_timestamp_millis(ms)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}
