//! The org theme and brand fonts (docs: orchestrator/api, "Theme and brand fonts").
//!
//! One theme row (`node_theme`, `CHECK id = 1`) and up to 24 uploaded WOFF2 fonts
//! (`node_theme_fonts`), in the single-row style of `node_notify`. The theme is a closed set of
//! token names with `#RRGGBB` colours; a theme that breaks a rule is refused with
//! `InvalidContract` (400) and nothing is stored. Changes write an audit record (actor, route,
//! changed token names, font digest).
//!
//! The company's rules for apps (`app_rules`) are a column of the same row and no part of
//! [`Theme`], so an unreadable theme never takes them with it, and no page is drawn with them.
//!
//! Tones (PP-R59): Jig's five plus `accent` and `muted`, one list with a fixed map to tokens; no
//! theme field carries a tone.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use base64::Engine as _;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use vam_spec::accents::{accent_names, is_accent};

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// The most a stored theme body may be.
pub const MAX_THEME_BYTES: usize = 96 * 1024;
/// The most a logo data URL may be.
pub const MAX_LOGO_BYTES: usize = 64 * 1024;
/// The most a font upload may be.
pub const MAX_FONT_BYTES: usize = 2 * 1024 * 1024;
/// The most uploaded fonts the node keeps.
pub const MAX_FONTS: usize = 24;
/// WCAG contrast the text/surface and brandText/brand pairs must reach.
pub const MIN_CONTRAST: f64 = 4.5;
/// The valid tone names: Jig's five plus `accent` and `muted`. One list, kept in `vam-spec` so the
/// Blocks checker and the org theme cannot drift apart.
pub use vam_spec::blocks::TONES;
const LOCKABLE: &[&str] = &["logo", "brand"];
/// The looks a company can pick for its apps. The Squrell App has their colours.
pub const LOOKS: [&str; 5] = ["clean", "paper", "soft", "slate", "bold"];
/// How much apps move.
pub const MOTIONS: [&str; 3] = ["normal", "calm", "none"];
const NORMAL_MOTION: &str = "normal";

/// The bundled font list, `spec/page/fonts.json`.
const BUNDLED_JSON: &str = include_str!("../../../spec/page/fonts.json");

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundledFont {
    pub family: String,
    pub weight: String,
    pub style: String,
    pub file: String,
}

#[derive(Deserialize)]
struct BundledList {
    fonts: Vec<BundledFont>,
}

/// The bundled fonts (family, weight or range, style, file).
pub fn bundled_fonts() -> &'static [BundledFont] {
    static LIST: OnceLock<Vec<BundledFont>> = OnceLock::new();
    LIST.get_or_init(|| {
        serde_json::from_str::<BundledList>(BUNDLED_JSON)
            .map(|l| l.fonts)
            .unwrap_or_else(|e| {
                tracing::error!(error = %e, "spec/page/fonts.json is not readable");
                Vec::new()
            })
    })
}

/// The distinct bundled family names, in list order.
pub fn bundled_families() -> Vec<String> {
    let mut seen = BTreeSet::new();
    bundled_fonts()
        .iter()
        .filter(|f| seen.insert(f.family.clone()))
        .map(|f| f.family.clone())
        .collect()
}

fn is_bundled_family(family: &str) -> bool {
    bundled_fonts()
        .iter()
        .any(|f| f.family.eq_ignore_ascii_case(family))
}

/// The token a tone paints with. Any name outside [`TONES`] is refused.
pub fn tone_token(tone: &str) -> Result<&'static str, OrchestratorError> {
    Ok(match tone {
        "neutral" => "text",
        "info" => "info",
        "success" => "success",
        "warning" => "warning",
        "danger" => "danger",
        "accent" => "brand",
        "muted" => "muted",
        other => {
            return Err(invalid(format!(
                "unknown tone `{other}`; the tones are {}",
                TONES.join(", ")
            )))
        }
    })
}

fn invalid(msg: impl Into<String>) -> OrchestratorError {
    OrchestratorError::InvalidContract(msg.into())
}

macro_rules! tokens {
    ($($field:ident => $name:literal = $default:literal),* $(,)?) => {
        /// The closed token names. A name outside this list is refused.
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields, default)]
        pub struct Tokens {
            $(#[serde(rename = $name)] pub $field: String,)*
        }

        impl Default for Tokens {
            fn default() -> Self {
                Self { $($field: $default.to_string(),)* }
            }
        }

        impl Tokens {
            /// Every token as `(name, value)`, in declaration order.
            pub fn entries(&self) -> Vec<(&'static str, &str)> {
                vec![$(($name, self.$field.as_str())),*]
            }
        }
    };
}

tokens! {
    brand => "brand" = "#1F6FEB",
    brand_text => "brandText" = "#FFFFFF",
    surface => "surface" = "#FFFFFF",
    surface_alt => "surfaceAlt" = "#F6F7F9",
    text => "text" = "#1A1D21",
    muted => "muted" = "#5B6470",
    border => "border" = "#E3E6EA",
    success => "success" = "#1A7F37",
    warning => "warning" = "#9A6700",
    danger => "danger" = "#CF222E",
    info => "info" = "#0969DA",
    font_body => "fontBody" = "Hanken Grotesk",
    font_heading => "fontHeading" = "Hanken Grotesk",
    font_mono => "fontMono" = "IBM Plex Mono",
    radius => "radius" = "8px",
    space_s => "spaceS" = "8px",
    space_m => "spaceM" = "16px",
    space_l => "spaceL" = "32px",
}

const COLOUR_TOKENS: usize = 11;
const FONT_TOKENS: [&str; 3] = ["fontBody", "fontHeading", "fontMono"];

/// The org theme. The VAM default is `Theme::default()`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Theme {
    pub tokens: Tokens,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logo: Option<String>,
    pub locked: Vec<String>,
    pub locale: String,
    pub currency: String,
    /// One of [`LOOKS`], or none: then apps have the saved colours.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "look_field"
    )]
    pub look: Option<String>,
    /// One of [`MOTIONS`].
    #[serde(deserialize_with = "motion_field")]
    pub motion: String,
    /// The colours that apps may use, each a name of `spec/page/accents.json` once. Left out means
    /// all of them, empty means none (FA-R348).
    #[serde(deserialize_with = "app_accents_field")]
    pub app_accents: Vec<String>,
}

fn look_error() -> String {
    format!("`look` must be one of {}", LOOKS.join(", "))
}

fn motion_error() -> String {
    format!("`motion` must be one of {}", MOTIONS.join(", "))
}

fn app_accents_error() -> String {
    format!(
        "`appAccents` must be a list of these names, each once: {}",
        accent_names().join(", ")
    )
}

/// Serde's own message for a value that is no text does not name the field.
fn look_field<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Option::deserialize(d).map_err(|_| serde::de::Error::custom(look_error()))
}

fn motion_field<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    String::deserialize(d).map_err(|_| serde::de::Error::custom(motion_error()))
}

fn app_accents_field<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    Vec::deserialize(d).map_err(|_| serde::de::Error::custom(app_accents_error()))
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            tokens: Tokens::default(),
            logo: None,
            locked: vec!["logo".into(), "brand".into()],
            locale: "en".into(),
            currency: "EUR".into(),
            look: None,
            motion: NORMAL_MOTION.into(),
            app_accents: accent_names().to_vec(),
        }
    }
}

fn parse_hex(v: &str) -> Option<[u8; 3]> {
    let b = v.as_bytes();
    if b.len() != 7 || b[0] != b'#' || !b[1..].iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    let p = |i: usize| u8::from_str_radix(&v[i..i + 2], 16).ok();
    Some([p(1)?, p(3)?, p(5)?])
}

fn luminance(rgb: [u8; 3]) -> f64 {
    let lin = |c: u8| {
        let c = f64::from(c) / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2])
}

/// WCAG contrast ratio of two `#RRGGBB` colours, or `None` if either is not one.
pub fn contrast_ratio(a: &str, b: &str) -> Option<f64> {
    let (la, lb) = (luminance(parse_hex(a)?), luminance(parse_hex(b)?));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    Some((hi + 0.05) / (lo + 0.05))
}

fn is_length(v: &str) -> bool {
    let unit = ["px", "rem", "em"].iter().find_map(|u| v.strip_suffix(u));
    let Some(num) = unit else { return false };
    let (int, frac) = num
        .split_once('.')
        .map_or((num, None), |(i, f)| (i, Some(f)));
    let digits = |s: &str, max: usize| {
        !s.is_empty() && s.len() <= max && s.bytes().all(|c| c.is_ascii_digit())
    };
    digits(int, 3) && frac.is_none_or(|f| digits(f, 3))
}

/// A BCP 47 language tag: `ll`, optional `Ssss` script, optional `RR` or `999` region.
pub fn valid_locale(v: &str) -> bool {
    let mut parts = v.split('-');
    let lang_ok = parts
        .next()
        .is_some_and(|l| (2..=3).contains(&l.len()) && l.bytes().all(|c| c.is_ascii_lowercase()));
    if !lang_ok {
        return false;
    }
    let mut rest: Vec<&str> = parts.collect();
    let is_script = |s: &str| {
        s.len() == 4
            && s.as_bytes()[0].is_ascii_uppercase()
            && s.as_bytes()[1..].iter().all(u8::is_ascii_lowercase)
    };
    let is_region = |s: &str| {
        (s.len() == 2 && s.bytes().all(|c| c.is_ascii_uppercase()))
            || (s.len() == 3 && s.bytes().all(|c| c.is_ascii_digit()))
    };
    if rest.first().is_some_and(|s| is_script(s)) {
        rest.remove(0);
    }
    if rest.first().is_some_and(|s| is_region(s)) {
        rest.remove(0);
    }
    rest.is_empty()
}

/// An ISO 4217-shaped code: three capital letters (no full list).
pub fn valid_currency(v: &str) -> bool {
    v.len() == 3 && v.bytes().all(|c| c.is_ascii_uppercase())
}

fn logo_mime_matches(mime: &str, bytes: &[u8]) -> bool {
    match mime {
        "image/png" => bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
        "image/jpeg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "image/webp" => bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        "image/avif" => {
            bytes.len() >= 12
                && &bytes[4..8] == b"ftyp"
                && (&bytes[8..12] == b"avif" || &bytes[8..12] == b"avis")
        }
        "image/svg+xml" => {
            let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]);
            let t = head.trim_start_matches('\u{feff}').trim_start();
            t.starts_with("<svg") || t.starts_with("<?xml")
        }
        _ => false,
    }
}

fn validate_logo(logo: &str) -> Result<(), OrchestratorError> {
    if logo.len() > MAX_LOGO_BYTES {
        return Err(invalid("logo is over 64 KiB"));
    }
    let rest = logo
        .strip_prefix("data:")
        .ok_or_else(|| invalid("logo must be a `data:` URL"))?;
    let (mime, payload) = rest
        .split_once(";base64,")
        .ok_or_else(|| invalid("logo must be a base64 `data:` URL"))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload)
        .map_err(|_| invalid("logo is not valid base64"))?;
    if !logo_mime_matches(mime, &bytes) {
        return Err(invalid(
            "logo must be PNG, JPEG, WebP, GIF, AVIF or SVG, and its bytes must match its type",
        ));
    }
    Ok(())
}

impl Theme {
    /// Checks every rule. `uploaded` is the set of uploaded font families.
    pub fn validate(&self, uploaded: &BTreeSet<String>) -> Result<(), OrchestratorError> {
        let entries = self.tokens.entries();
        for (name, value) in entries.iter().take(COLOUR_TOKENS) {
            if parse_hex(value).is_none() {
                return Err(invalid(format!("token `{name}` must be a #RRGGBB colour")));
            }
        }
        for (name, value) in entries.iter().skip(COLOUR_TOKENS) {
            if FONT_TOKENS.contains(name) {
                let known =
                    bundled_fonts().iter().any(|f| f.family == *value) || uploaded.contains(*value);
                if !known {
                    return Err(invalid(format!(
                        "token `{name}`: font `{value}` is neither bundled nor uploaded"
                    )));
                }
            } else if !is_length(value) {
                return Err(invalid(format!(
                    "token `{name}` must be a length such as 8px, 0.5rem or 1em"
                )));
            }
        }
        let t = &self.tokens;
        for (fg, bg, label) in [
            (&t.text, &t.surface, "text on surface"),
            (&t.brand_text, &t.brand, "brandText on brand"),
        ] {
            let ratio = contrast_ratio(fg, bg).unwrap_or(0.0);
            if ratio < MIN_CONTRAST {
                return Err(invalid(format!(
                    "{label} has contrast {ratio:.2}:1; it must be at least 4.5:1"
                )));
            }
        }
        if let Some(logo) = &self.logo {
            validate_logo(logo)?;
        }
        for item in &self.locked {
            if !LOCKABLE.contains(&item.as_str()) {
                return Err(invalid(format!(
                    "`locked` may only hold logo and brand, not `{item}`"
                )));
            }
        }
        if !valid_locale(&self.locale) {
            return Err(invalid("locale must be a language tag such as en or pt-BR"));
        }
        if !valid_currency(&self.currency) {
            return Err(invalid(
                "currency must be three capital letters such as EUR",
            ));
        }
        if self
            .look
            .as_deref()
            .is_some_and(|look| !LOOKS.contains(&look))
        {
            return Err(invalid(look_error()));
        }
        if !MOTIONS.contains(&self.motion.as_str()) {
            return Err(invalid(motion_error()));
        }
        let mut seen = BTreeSet::new();
        if !self
            .app_accents
            .iter()
            .all(|name| is_accent(name) && seen.insert(name))
        {
            return Err(invalid(app_accents_error()));
        }
        Ok(())
    }

    /// Names of what differs from `before`: token names, then `logo`, `locked`, `locale`,
    /// `currency`, `look`, `motion`, `appAccents`.
    pub fn changed_names(&self, before: &Theme) -> Vec<String> {
        let mut out: Vec<String> = self
            .tokens
            .entries()
            .iter()
            .zip(before.tokens.entries())
            .filter(|((_, a), (_, b))| a != b)
            .map(|((n, _), _)| (*n).to_string())
            .collect();
        for (name, same) in [
            ("logo", self.logo == before.logo),
            ("locked", self.locked == before.locked),
            ("locale", self.locale == before.locale),
            ("currency", self.currency == before.currency),
            ("look", self.look == before.look),
            ("motion", self.motion == before.motion),
            ("appAccents", self.app_accents == before.app_accents),
        ] {
            if !same {
                out.push(name.to_string());
            }
        }
        out
    }
}

/// An uploaded brand font (without its bytes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeFont {
    pub name: String,
    pub family: String,
    pub weight: u32,
    pub style: String,
    pub digest: String,
    pub bytes: u64,
    pub created_at: i64,
}

/// A font name: `[a-z0-9-]{1,48}`.
pub fn valid_font_name(name: &str) -> bool {
    (1..=48).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

fn valid_family(family: &str) -> bool {
    (1..=64).contains(&family.len())
        && family == family.trim()
        && family
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b' ' | b'.' | b'_' | b'-'))
}

/// Checks a font PUT's name, family, weight and style, and the `wOF2` magic. Returns the weight.
pub fn validate_font_upload(
    name: &str,
    family: &str,
    weight: &str,
    style: &str,
    bytes: &[u8],
) -> Result<u32, OrchestratorError> {
    if !valid_font_name(name) {
        return Err(invalid("font name must be 1 to 48 of a-z, 0-9 and -"));
    }
    if !valid_family(family) {
        return Err(invalid(
            "family must be 1 to 64 letters, digits, spaces, dots, dashes or underscores",
        ));
    }
    if is_bundled_family(family) {
        return Err(invalid(format!("family `{family}` is a bundled font")));
    }
    let weight: u32 = weight
        .parse()
        .ok()
        .filter(|w| (100..=900).contains(w))
        .ok_or_else(|| invalid("weight must be a whole number from 100 to 900"))?;
    if style != "normal" && style != "italic" {
        return Err(invalid("style must be normal or italic"));
    }
    if !bytes.starts_with(b"wOF2") {
        return Err(invalid("the file is not WOFF2 (it must start with wOF2)"));
    }
    Ok(weight)
}

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS node_theme (
            id INTEGER PRIMARY KEY CHECK (id = 1),
            theme_json TEXT NOT NULL,
            updated_at INTEGER NOT NULL,
            updated_by TEXT NOT NULL
        );
        CREATE TABLE IF NOT EXISTS node_theme_fonts (
            name TEXT PRIMARY KEY,
            family TEXT NOT NULL,
            style TEXT NOT NULL,
            weight INTEGER NOT NULL,
            digest TEXT NOT NULL,
            bytes INTEGER NOT NULL,
            woff2 BLOB NOT NULL,
            created_by TEXT NOT NULL,
            created_at INTEGER NOT NULL
        );
        ",
    )?;
    crate::spaces::add_column_if_missing(
        connection,
        "node_theme",
        "app_rules",
        "TEXT NOT NULL DEFAULT ''",
    )?;
    Ok(())
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn read_theme(c: &Connection) -> Result<(Theme, Option<i64>), OrchestratorError> {
    let row: Option<(String, i64)> = c
        .query_row(
            "SELECT theme_json, updated_at FROM node_theme WHERE id = 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    Ok(match row {
        None => (Theme::default(), None),
        Some((json, at)) => match serde_json::from_str::<Theme>(&json) {
            Ok(t) => (t, Some(at)),
            Err(e) => {
                tracing::error!(error = %e, "stored theme is unreadable; answering the VAM default");
                (Theme::default(), None)
            }
        },
    })
}

/// A query of its own: the rules are there also when the stored theme can't be read (FA-R201).
fn read_app_rules(c: &Connection) -> Result<String, OrchestratorError> {
    Ok(
        c.query_row("SELECT app_rules FROM node_theme WHERE id = 1", [], |r| {
            r.get(0)
        })
        .optional()?
        .unwrap_or_default(),
    )
}

const FONT_COLUMNS: &str = "name, family, weight, style, digest, bytes, created_at";

fn font_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ThemeFont> {
    Ok(ThemeFont {
        name: r.get(0)?,
        family: r.get(1)?,
        weight: r.get(2)?,
        style: r.get(3)?,
        digest: r.get(4)?,
        bytes: r.get::<_, i64>(5)? as u64,
        created_at: r.get(6)?,
    })
}

fn read_fonts(c: &Connection) -> Result<Vec<ThemeFont>, OrchestratorError> {
    let mut stmt = c.prepare(&format!(
        "SELECT {FONT_COLUMNS} FROM node_theme_fonts ORDER BY created_at, rowid"
    ))?;
    let rows = stmt.query_map([], font_from_row)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

fn read_font(c: &Connection, name: &str) -> Result<Option<ThemeFont>, OrchestratorError> {
    Ok(c.query_row(
        &format!("SELECT {FONT_COLUMNS} FROM node_theme_fonts WHERE name = ?1"),
        params![name],
        font_from_row,
    )
    .optional()?)
}

impl SqliteWorkflowStore {
    fn theme_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>, OrchestratorError> {
        self.connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)
    }

    /// The stored theme and when it was stored, or the VAM default (no time) when none is set or
    /// the row cannot be read (logged).
    pub fn node_theme(&self) -> Result<(Theme, Option<i64>), OrchestratorError> {
        read_theme(&*self.theme_conn()?)
    }

    /// The company's rules for apps, `""` when there are none.
    pub fn app_rules(&self) -> Result<String, OrchestratorError> {
        read_app_rules(&*self.theme_conn()?)
    }

    /// Validates and stores the theme (all or nothing), then audits it. Returns the stored time.
    /// `rules` are the tidied rules for apps (`app_rules::tidy`); `None` keeps the saved ones.
    pub fn put_node_theme(
        &self,
        actor: &str,
        theme: &Theme,
        rules: Option<&str>,
    ) -> Result<i64, OrchestratorError> {
        let at = now_secs();
        let changed = {
            let conn = self.theme_conn()?;
            let uploaded: BTreeSet<String> =
                read_fonts(&conn)?.into_iter().map(|f| f.family).collect();
            theme.validate(&uploaded)?;
            let (before, _) = read_theme(&conn)?;
            let rules_before = read_app_rules(&conn)?;
            let json =
                serde_json::to_string(theme).map_err(|e| OrchestratorError::Core(e.to_string()))?;
            if json.len() > MAX_THEME_BYTES {
                return Err(invalid("theme is over 96 KiB"));
            }
            conn.execute(
                "INSERT INTO node_theme (id, theme_json, updated_at, updated_by, app_rules)
                 VALUES (1, ?1, ?2, ?3, COALESCE(?4, ''))
                 ON CONFLICT(id) DO UPDATE SET theme_json = excluded.theme_json,
                     updated_at = excluded.updated_at, updated_by = excluded.updated_by,
                     app_rules = COALESCE(?4, node_theme.app_rules)",
                params![json, at, actor, rules],
            )?;
            let mut changed = theme.changed_names(&before);
            // The name only: the text never goes into a record or a log (FA-R203).
            if rules.is_some_and(|rules| rules != rules_before) {
                changed.push("appRules".to_string());
            }
            changed
        };
        let payload = json!({ "route": "PUT /v1/node/theme", "actor": actor, "changed": changed });
        self.record_identity_audit_event(
            actor,
            "vam.v1.theme.put",
            payload.to_string().as_bytes(),
        )?;
        Ok(at)
    }

    /// The uploaded fonts, oldest first.
    pub fn list_theme_fonts(&self) -> Result<Vec<ThemeFont>, OrchestratorError> {
        read_fonts(&*self.theme_conn()?)
    }

    /// One font's record and its WOFF2 bytes.
    pub fn theme_font(
        &self,
        name: &str,
    ) -> Result<Option<(ThemeFont, Vec<u8>)>, OrchestratorError> {
        let conn = self.theme_conn()?;
        let Some(font) = read_font(&conn, name)? else {
            return Ok(None);
        };
        let bytes: Vec<u8> = conn.query_row(
            "SELECT woff2 FROM node_theme_fonts WHERE name = ?1",
            params![name],
            |r| r.get(0),
        )?;
        Ok(Some((font, bytes)))
    }

    /// Stores a font, replacing the one of the same name. A repeat of the same upload (same name,
    /// family, weight, style and digest) answers the stored record and writes no second audit
    /// record. A 25th name is a conflict. The caller has checked the size (`MAX_FONT_BYTES`).
    pub fn put_theme_font(
        &self,
        actor: &str,
        name: &str,
        family: &str,
        weight: &str,
        style: &str,
        bytes: &[u8],
    ) -> Result<ThemeFont, OrchestratorError> {
        let weight = validate_font_upload(name, family, weight, style, bytes)?;
        let digest = format!("{:x}", Sha256::digest(bytes));
        let font = {
            let conn = self.theme_conn()?;
            let existing = read_font(&conn, name)?;
            if let Some(same) = existing.as_ref().filter(|e| {
                e.digest == digest && e.family == family && e.weight == weight && e.style == style
            }) {
                return Ok(same.clone());
            }
            // Replacing a font under a new family must not orphan a theme token that names the
            // old family (the same rule as DELETE, PP-R49).
            if let Some(old) = existing.as_ref().filter(|e| e.family != family) {
                let (theme, _) = read_theme(&conn)?;
                if let Some((token, _)) = theme
                    .tokens
                    .entries()
                    .into_iter()
                    .find(|(n, v)| FONT_TOKENS.contains(n) && *v == old.family)
                {
                    return Err(OrchestratorError::Conflict(format!(
                        "font `{name}` is in use: theme token `{token}` names `{}`",
                        old.family
                    )));
                }
            }
            if existing.is_none() && read_fonts(&conn)?.len() >= MAX_FONTS {
                return Err(OrchestratorError::Conflict(format!(
                    "the node holds {MAX_FONTS} brand fonts already; delete one first"
                )));
            }
            conn.execute(
                "INSERT INTO node_theme_fonts
                     (name, family, style, weight, digest, bytes, woff2, created_by, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(name) DO UPDATE SET family = excluded.family, style = excluded.style,
                     weight = excluded.weight, digest = excluded.digest, bytes = excluded.bytes,
                     woff2 = excluded.woff2",
                params![
                    name,
                    family,
                    style,
                    weight,
                    digest,
                    bytes.len() as i64,
                    bytes,
                    actor,
                    now_secs()
                ],
            )?;
            read_font(&conn, name)?
                .ok_or_else(|| OrchestratorError::Core("font row missing after write".into()))?
        };
        let payload = json!({
            "route": "PUT /v1/node/theme/fonts/{name}", "actor": actor, "name": name,
            "family": family, "digest": digest,
        });
        self.record_identity_audit_event(
            actor,
            "vam.v1.theme.font.put",
            payload.to_string().as_bytes(),
        )?;
        Ok(font)
    }

    /// Deletes a font. Unknown is not found; a font whose family a theme token names is a conflict.
    pub fn delete_theme_font(&self, actor: &str, name: &str) -> Result<(), OrchestratorError> {
        let digest = {
            let conn = self.theme_conn()?;
            let font = read_font(&conn, name)?
                .ok_or_else(|| OrchestratorError::NotFound(format!("font `{name}` not found")))?;
            let (theme, _) = read_theme(&conn)?;
            if let Some((token, _)) = theme
                .tokens
                .entries()
                .into_iter()
                .find(|(n, v)| FONT_TOKENS.contains(n) && *v == font.family)
            {
                return Err(OrchestratorError::Conflict(format!(
                    "font `{name}` is in use: theme token `{token}` names `{}`",
                    font.family
                )));
            }
            conn.execute(
                "DELETE FROM node_theme_fonts WHERE name = ?1",
                params![name],
            )?;
            font.digest
        };
        let payload = json!({
            "route": "DELETE /v1/node/theme/fonts/{name}", "actor": actor, "name": name,
            "digest": digest,
        });
        self.record_identity_audit_event(
            actor,
            "vam.v1.theme.font.deleted",
            payload.to_string().as_bytes(),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::{HeaderMap, Request, StatusCode};
    use serde_json::Value;
    use tower::ServiceExt;
    use vam_core::{CidAllocator, MockVmm};

    use super::*;
    use crate::api::auth::ControlPlanePdp;
    use crate::api::{self, AppState};
    use crate::keys::{mint_api_key_secret, MEMBER_SCOPES, ORG_ADMIN_SCOPES};
    use crate::manager::SessionManager;
    use crate::secrets::SecretsVault;
    use crate::users::UserRole;
    use crate::VmmFactory;

    const WOFF2: &[u8] = b"wOF2\x00\x01\x00\x00tiny";

    fn store() -> Arc<SqliteWorkflowStore> {
        Arc::new(SqliteWorkflowStore::in_memory().unwrap())
    }

    struct World {
        store: Arc<SqliteWorkflowStore>,
        app: axum::Router,
        admin: String,
        member: String,
    }

    fn world() -> World {
        let store = store();
        store
            .create_managed_user("admin", "admin", "admin-secret", UserRole::OrgAdmin)
            .unwrap();
        store
            .create_managed_user("alice", "alice", "alice-secret", UserRole::Member)
            .unwrap();
        let key = |user: &str, scopes: &[&str]| {
            let secret = mint_api_key_secret();
            let scopes: Vec<String> = scopes.iter().map(|s| (*s).to_string()).collect();
            store
                .create_api_key_owned(
                    &format!("key-{user}"),
                    user,
                    &secret,
                    &format!("User::\"{user}\""),
                    &scopes,
                    user,
                )
                .unwrap();
            secret
        };
        let admin = key("admin", ORG_ADMIN_SCOPES);
        let member = key("alice", MEMBER_SCOPES);
        if std::env::var("VAM_DRIVE9_ROOT").is_err() {
            std::env::set_var("VAM_DRIVE9_ROOT", "/tmp/vam-test-drive9");
        }
        let vault = SecretsVault::for_tests(store.clone());
        let vmm_factory: VmmFactory = Arc::new(|_, _| Box::new(MockVmm::new()));
        let (manager, _rx) = SessionManager::new(
            store.clone(),
            Arc::new(CidAllocator::default()),
            vmm_factory,
        );
        let state = AppState {
            store: store.clone(),
            vault,
            manager,
            pdp: Arc::new(ControlPlanePdp::new().unwrap()),
            listen_addr: "127.0.0.1:8080".into(),
            draining: Arc::new(AtomicBool::new(false)),
            ready: Arc::new(AtomicBool::new(true)),
            e2e_mock_scripts: false,
        };
        World {
            store,
            app: api::router(state),
            admin,
            member,
        }
    }

    async fn send(
        w: &World,
        method: &str,
        path: &str,
        bearer: &str,
        key: Option<&str>,
        body: Vec<u8>,
    ) -> (StatusCode, HeaderMap, Vec<u8>) {
        let mut b = Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", format!("Bearer {bearer}"));
        if let Some(k) = key {
            b = b.header("idempotency-key", k);
        }
        let resp = w
            .app
            .clone()
            .oneshot(b.body(Body::from(body)).unwrap())
            .await
            .unwrap();
        let (status, headers) = (resp.status(), resp.headers().clone());
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec();
        (status, headers, bytes)
    }

    fn json_of(b: &[u8]) -> serde_json::Value {
        serde_json::from_slice(b).unwrap_or(serde_json::Value::Null)
    }

    fn font_path(name: &str, family: &str, weight: &str, style: &str) -> String {
        format!(
            "/v1/node/theme/fonts/{name}?family={}&weight={weight}&style={style}",
            family.replace(' ', "%20")
        )
    }

    #[test]
    fn tables_created_on_start() {
        let s = store();
        let conn = s.connection.lock().unwrap();
        for table in ["node_theme", "node_theme_fonts"] {
            let n: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "{table}");
        }
        // Single row: id other than 1 is refused by the table.
        assert!(conn
            .execute(
                "INSERT INTO node_theme (id, theme_json, updated_at, updated_by) VALUES (2, '{}', 0, 'x')",
                [],
            )
            .is_err());
    }

    #[test]
    fn default_when_unset() {
        let s = store();
        let (theme, at) = s.node_theme().unwrap();
        assert_eq!(theme, Theme::default());
        assert!(at.is_none());
        assert_eq!(theme.locale, "en");
        assert_eq!(theme.currency, "EUR");
        theme.validate(&BTreeSet::new()).unwrap();
        assert_eq!(bundled_fonts().len(), 12);
        assert!(bundled_families().contains(&"Hanken Grotesk".to_string()));
    }

    #[test]
    fn default_when_row_unreadable() {
        let s = store();
        s.connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO node_theme (id, theme_json, updated_at, updated_by) VALUES (1, 'not json', 5, 'x')",
                [],
            )
            .unwrap();
        let (theme, at) = s.node_theme().unwrap();
        assert_eq!(theme, Theme::default());
        assert!(at.is_none());
    }

    #[tokio::test]
    async fn put_needs_users_admin() {
        let w = world();
        let body = serde_json::to_vec(&Theme::default()).unwrap();
        let (st, _, _) = send(
            &w,
            "PUT",
            "/v1/node/theme",
            &w.member,
            Some("k"),
            body.clone(),
        )
        .await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (st, _, b) = send(&w, "PUT", "/v1/node/theme", &w.admin, None, body.clone()).await;
        assert_eq!(
            st,
            StatusCode::BAD_REQUEST,
            "{}",
            String::from_utf8_lossy(&b)
        );
        let (st, _, b) = send(&w, "PUT", "/v1/node/theme", &w.admin, Some("k"), body).await;
        assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
        let (st, _, b) = send(&w, "GET", "/v1/node/theme", &w.member, None, vec![]).await;
        assert_eq!(st, StatusCode::OK);
        let v = json_of(&b);
        assert!(v["updatedAt"].is_number() && v["bundledFonts"].is_array());
        assert_eq!(v["tokens"]["brand"], "#1F6FEB");
    }

    fn with(f: impl FnOnce(&mut Theme)) -> Theme {
        let mut t = Theme::default();
        f(&mut t);
        t
    }

    #[test]
    fn refuses_each_rule() {
        let none = BTreeSet::new();
        let png = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\n....");
        let cases: Vec<(&str, Theme)> = vec![
            ("bad hex", with(|t| t.tokens.brand = "blue".into())),
            ("short hex", with(|t| t.tokens.border = "#FFF".into())),
            ("text contrast", with(|t| t.tokens.text = "#CCCCCC".into())),
            (
                "brand contrast",
                with(|t| t.tokens.brand_text = t.tokens.brand.clone()),
            ),
            (
                "unknown font",
                with(|t| t.tokens.font_body = "Comic Sans".into()),
            ),
            ("bad length", with(|t| t.tokens.radius = "8px; x".into())),
            ("locked item", with(|t| t.locked = vec!["text".into()])),
            (
                "logo not data",
                with(|t| t.logo = Some("https://x/y.png".into())),
            ),
            (
                "logo bad type",
                with(|t| t.logo = Some(format!("data:text/html;base64,{png}"))),
            ),
            (
                "logo bytes do not match type",
                with(|t| t.logo = Some(format!("data:image/jpeg;base64,{png}"))),
            ),
            (
                "logo over 64 KiB",
                with(|t| {
                    t.logo = Some(format!(
                        "data:image/svg+xml;base64,{}",
                        base64::engine::general_purpose::STANDARD
                            .encode(format!("<svg>{}</svg>", "a".repeat(MAX_LOGO_BYTES)))
                    ))
                }),
            ),
            ("locale", with(|t| t.locale = "not a locale".into())),
            ("currency", with(|t| t.currency = "euros".into())),
            ("look", with(|t| t.look = Some("neon".into()))),
            ("motion", with(|t| t.motion = "fast".into())),
        ];
        for (label, theme) in &cases {
            assert!(
                matches!(
                    theme.validate(&none),
                    Err(OrchestratorError::InvalidContract(_))
                ),
                "{label}"
            );
        }
        // Unknown names do not even parse.
        assert!(serde_json::from_str::<Theme>(r##"{"tokens":{"colour":"#112233"}}"##).is_err());
        assert!(serde_json::from_str::<Theme>(r#"{"extra":1}"#).is_err());
        // A good logo of each kind is accepted.
        let good = with(|t| t.logo = Some(format!("data:image/png;base64,{png}")));
        good.validate(&none).unwrap();
        // An uploaded family is a valid font.
        let up: BTreeSet<String> = ["Acme Sans".to_string()].into();
        with(|t| t.tokens.font_body = "Acme Sans".into())
            .validate(&up)
            .unwrap();
    }

    #[tokio::test]
    async fn look_and_motion_are_saved_answered_and_refused_by_name() {
        let w = world();
        let put = |body: &str| body.as_bytes().to_vec();
        let get = || send(&w, "GET", "/v1/node/theme", &w.member, None, vec![]);

        // Without a saved theme, and without them in a saved one (AL-R701).
        let v = json_of(&get().await.2);
        assert!(v.get("look").is_none());
        assert_eq!(v["motion"], "normal");

        for look in LOOKS {
            for motion in MOTIONS {
                let body = json!({ "look": look, "motion": motion }).to_string();
                let (st, _, b) = send(
                    &w,
                    "PUT",
                    "/v1/node/theme",
                    &w.admin,
                    Some("k"),
                    body.into_bytes(),
                )
                .await;
                assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
                let v = json_of(&get().await.2);
                assert_eq!((&v["look"], &v["motion"]), (&json!(look), &json!(motion)));
            }
        }

        // Any other value is refused, the message names the field, and nothing changes (AL-R702).
        for (field, body) in [
            ("look", r#"{"look":"neon"}"#),
            ("look", r#"{"look":"Clean"}"#),
            ("look", r#"{"look":""}"#),
            ("look", r#"{"look":3}"#),
            ("motion", r#"{"motion":"fast"}"#),
            ("motion", r#"{"motion":null}"#),
            ("motion", r#"{"motion":1.5}"#),
        ] {
            let (st, _, b) =
                send(&w, "PUT", "/v1/node/theme", &w.admin, Some("k"), put(body)).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{body}");
            let message = json_of(&b)["message"].to_string();
            assert!(message.contains(&format!("`{field}`")), "{body}: {message}");
        }
        let v = json_of(&get().await.2);
        assert_eq!((&v["look"], &v["motion"]), (&json!("bold"), &json!("none")));

        // A `PUT` replaces the whole theme, so what is left out is unset (AL-R700).
        let (st, _, _) = send(&w, "PUT", "/v1/node/theme", &w.admin, Some("k"), put("{}")).await;
        assert_eq!(st, StatusCode::OK);
        let v = json_of(&get().await.2);
        assert!(v.get("look").is_none());
        assert_eq!(v["motion"], "normal");
    }

    #[tokio::test]
    async fn app_accents_are_saved_answered_and_refused_by_name() {
        let w = world();
        let read = || async {
            let (_, _, b) = send(&w, "GET", "/v1/node/theme", &w.member, None, vec![]).await;
            json_of(&b)["appAccents"].clone()
        };
        let all = json!(accent_names());
        assert_eq!(read().await, all);

        for list in [json!([]), json!(["teal"]), json!(["red", "blue"])] {
            let (st, v) = put_theme(&w, json!({ "appAccents": list.clone() })).await;
            assert_eq!((st, &v["appAccents"]), (StatusCode::OK, &list));
        }
        // A refusal names the field and changes nothing.
        for bad in [
            json!(["turquoise"]),
            json!(["Teal"]),
            json!(["teal", "teal"]),
            json!("teal"),
            json!(null),
            json!([1]),
        ] {
            let (st, v) = put_theme(&w, json!({ "appAccents": bad.clone() })).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{bad}");
            assert!(v["message"].to_string().contains("`appAccents`"), "{v}");
        }
        let body = br#"{"appAccents":["teal"]}"#.to_vec();
        let (st, _, _) = send(&w, "PUT", "/v1/node/theme", &w.member, Some("k"), body).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        assert_eq!(read().await, json!(["red", "blue"]));
        // Left out means all of them.
        put_theme(&w, json!({})).await;
        assert_eq!(read().await, all);
    }

    #[test]
    fn a_copy_of_the_database_keeps_the_app_accents() {
        let s = store();
        let theme = with(|t| t.app_accents = vec!["teal".into()]);
        s.put_node_theme("admin", &theme, None).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("copy.db");
        s.connection
            .lock()
            .unwrap()
            .execute("VACUUM INTO ?1", params![file.display().to_string()])
            .unwrap();
        let copy = Connection::open(&file).unwrap();
        assert_eq!(read_theme(&copy).unwrap().0.app_accents, ["teal"]);
        // What a page is drawn with has the list.
        assert_eq!(crate::app_call_page::node_theme(&s).accents, ["teal"]);
    }

    #[tokio::test]
    async fn refused_theme_over_96_kib_and_nothing_stored() {
        let w = world();
        let big = format!(r#"{{"logo":"{}"}}"#, "a".repeat(MAX_THEME_BYTES));
        let (st, _, b) = send(
            &w,
            "PUT",
            "/v1/node/theme",
            &w.admin,
            Some("k"),
            big.into_bytes(),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(json_of(&b)["code"], "InvalidArgument");
        assert!(w.store.node_theme().unwrap().1.is_none());
    }

    #[test]
    fn contrast_ratio_matches_wcag() {
        let black_white = contrast_ratio("#000000", "#FFFFFF").unwrap();
        assert!((black_white - 21.0).abs() < 1e-9);
        assert!((contrast_ratio("#FFFFFF", "#FFFFFF").unwrap() - 1.0).abs() < 1e-9);
        // #767676 on white is the classic 4.54:1 pass; #777777 is 4.48:1, a fail.
        assert!(contrast_ratio("#767676", "#FFFFFF").unwrap() >= MIN_CONTRAST);
        assert!(contrast_ratio("#777777", "#FFFFFF").unwrap() < MIN_CONTRAST);
        assert!(contrast_ratio("red", "#FFFFFF").is_none());
    }

    #[test]
    fn locale_and_currency_defaults_and_refusals() {
        let t: Theme = serde_json::from_str("{}").unwrap();
        assert_eq!((t.locale.as_str(), t.currency.as_str()), ("en", "EUR"));
        for ok in ["en", "fil", "pt-BR", "zh-Hant", "zh-Hant-TW", "es-419"] {
            assert!(valid_locale(ok), "{ok}");
        }
        for bad in [
            "",
            "e",
            "EN",
            "en_US",
            "en-us",
            "en-BR-x",
            "not a locale",
            "english",
        ] {
            assert!(!valid_locale(bad), "{bad}");
        }
        assert!(valid_currency("USD") && valid_currency("EUR"));
        for bad in ["", "eu", "euro", "euros", "eur", "E1R"] {
            assert!(!valid_currency(bad), "{bad}");
        }
    }

    #[test]
    fn tones_are_the_seven() {
        assert_eq!(TONES.len(), 7);
        for (tone, token) in [
            ("neutral", "text"),
            ("info", "info"),
            ("success", "success"),
            ("warning", "warning"),
            ("danger", "danger"),
            ("accent", "brand"),
            ("muted", "muted"),
        ] {
            assert_eq!(tone_token(tone).unwrap(), token);
        }
        let names: BTreeSet<&str> = Theme::default()
            .tokens
            .entries()
            .iter()
            .map(|(n, _)| *n)
            .collect();
        assert!(TONES.iter().all(|t| names.contains(tone_token(t).unwrap())));
        for bad in ["", "primary", "Accent", "error", "brand"] {
            assert!(
                matches!(tone_token(bad), Err(OrchestratorError::InvalidContract(_))),
                "{bad}"
            );
        }
    }

    async fn put_theme(w: &World, body: Value) -> (StatusCode, Value) {
        let body = body.to_string().into_bytes();
        let (st, _, b) = send(w, "PUT", "/v1/node/theme", &w.admin, Some("k"), body).await;
        (st, json_of(&b))
    }

    fn row(w: &World) -> (String, String) {
        w.store
            .connection
            .lock()
            .unwrap()
            .query_row("SELECT theme_json, app_rules FROM node_theme", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap()
    }

    #[tokio::test]
    async fn rules_are_saved_kept_when_left_out_and_removed_by_an_empty_text() {
        let w = world();
        let get = || send(&w, "GET", "/v1/node/theme", &w.member, None, vec![]);
        assert_eq!(json_of(&get().await.2)["appRules"], "");

        let (st, v) = put_theme(&w, json!({ "appRules": "  One.\r\nTwo.\n" })).await;
        assert_eq!((st, &v["appRules"]), (StatusCode::OK, &json!("One.\nTwo.")));
        // Left out, the rules stay and every other field that is left out is unset.
        let (_, v) = put_theme(&w, json!({ "look": "paper" })).await;
        assert_eq!(v["appRules"], "One.\nTwo.");
        let (_, v) = put_theme(&w, json!({})).await;
        assert!(v.get("look").is_none());
        assert_eq!(json_of(&get().await.2)["appRules"], "One.\nTwo.");

        for empty in ["", " \n\t "] {
            put_theme(&w, json!({ "appRules": "Rule." })).await;
            let (st, v) = put_theme(&w, json!({ "appRules": empty })).await;
            assert_eq!((st, &v["appRules"]), (StatusCode::OK, &json!("")));
        }
    }

    #[tokio::test]
    async fn refused_rules_or_theme_change_nothing() {
        let w = world();
        put_theme(&w, json!({ "look": "paper", "appRules": "Kept." })).await;
        let before = row(&w);
        for rules in [
            json!(null),
            json!(5),
            json!("a".repeat(4097)),
            json!("hidden\u{0}"),
        ] {
            let (st, v) = put_theme(&w, json!({ "look": "bold", "appRules": rules })).await;
            assert_eq!(st, StatusCode::BAD_REQUEST);
            let message = v["message"].as_str().unwrap();
            assert!(message.contains("`appRules`"), "{message}");
            assert!(!message.contains("hidden") && !message.contains("aaaa"));
            assert_eq!(row(&w), before);
        }
        let (st, _) = put_theme(&w, json!({ "look": "neon", "appRules": "New." })).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(row(&w), before);
    }

    #[tokio::test]
    async fn the_largest_logo_and_the_longest_rules_fit_together() {
        let w = world();
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        // The most bytes whose data URL is within the limit.
        png.resize((MAX_LOGO_BYTES - "data:image/png;base64,".len()) / 4 * 3, 0);
        let logo = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(png)
        );
        // Two bytes each in JSON, the longest a kept character can be there.
        let rules = format!("a{}a", "\n".repeat(4094));
        let (st, v) = put_theme(&w, json!({ "logo": logo, "appRules": rules })).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(v["appRules"], json!(rules));
    }

    #[tokio::test]
    async fn an_unreadable_theme_never_takes_the_rules_with_it() {
        let w = world();
        put_theme(&w, json!({ "appRules": "Kept." })).await;
        w.store
            .connection
            .lock()
            .unwrap()
            .execute("UPDATE node_theme SET theme_json = 'not json'", [])
            .unwrap();
        assert_eq!(w.store.app_rules().unwrap(), "Kept.");
        let (_, _, b) = send(&w, "GET", "/v1/node/theme", &w.member, None, vec![]).await;
        assert_eq!(json_of(&b)["appRules"], "Kept.");
        // A client that does not send the field writes a new theme over it.
        let (st, v) = put_theme(&w, json!({ "look": "paper" })).await;
        assert_eq!((st, &v["appRules"]), (StatusCode::OK, &json!("Kept.")));
    }

    #[test]
    fn a_table_without_the_column_gets_it_and_keeps_its_theme() {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(
            "CREATE TABLE node_theme (id INTEGER PRIMARY KEY CHECK (id = 1),
                 theme_json TEXT NOT NULL, updated_at INTEGER NOT NULL, updated_by TEXT NOT NULL);
             INSERT INTO node_theme VALUES (1, '{\"look\":\"paper\"}', 5, 'x');",
        )
        .unwrap();
        initialize_schema(&c).unwrap();
        initialize_schema(&c).unwrap();
        assert_eq!(read_app_rules(&c).unwrap(), "");
        assert_eq!(read_theme(&c).unwrap().0.look.as_deref(), Some("paper"));
    }

    #[test]
    fn audit_names_the_rules_and_no_page_theme_holds_them() {
        let s = store();
        s.set_audit_ledger(Arc::new(vam_telemetry::PartitionedAuditLedger::new()));
        let theme = Theme::default();
        for rules in [Some("Company secret."), Some("Company secret."), None] {
            s.put_node_theme("admin", &theme, rules).unwrap();
        }
        let digests: Vec<String> = partition(&s)
            .iter()
            .map(|r| r.payload_digest.clone())
            .collect();
        let digest = |changed: Value| {
            let payload =
                json!({ "route": "PUT /v1/node/theme", "actor": "admin", "changed": changed });
            format!("{:x}", Sha256::digest(payload.to_string().as_bytes()))
        };
        // Named when they change, and only then. The digest is of the whole payload, so no text.
        assert_eq!(
            digests,
            [
                digest(json!(["appRules"])),
                digest(json!([])),
                digest(json!([]))
            ]
        );
        // What a page is drawn with has no field for them.
        let drawn = format!(
            "{}{:?}{:?}",
            serde_json::to_string(&s.node_theme().unwrap().0).unwrap(),
            crate::app_call_page::node_theme(&s),
            crate::outbox::card_theme(&s),
        );
        assert!(!drawn.contains("Company secret"), "{drawn}");
    }

    fn partition(store: &SqliteWorkflowStore) -> Vec<vam_telemetry::AuditRecord> {
        let key = vam_telemetry::tenant::TenantContext::partition_key(
            vam_telemetry::current_tenant_id().as_str(),
            crate::workflow::IDENTITY_AUDIT_PARTITION,
        );
        store.audit_ledger().unwrap().read_partition(&key)
    }

    #[test]
    fn audit_names_changed_tokens() {
        let s = store();
        s.set_audit_ledger(Arc::new(vam_telemetry::PartitionedAuditLedger::new()));
        s.put_node_theme(
            "admin",
            &with(|t| {
                t.tokens.brand = "#0B5FFF".into();
                t.locale = "pt-BR".into();
                t.look = Some("paper".into());
                t.motion = "calm".into();
                t.app_accents = Vec::new();
            }),
            None,
        )
        .unwrap();
        let records = partition(&s);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].event_type, "vam.v1.theme.put");
        assert_eq!(records[0].user_id.as_deref(), Some("admin"));
        let expected = json!({
            "route": "PUT /v1/node/theme", "actor": "admin", "changed": ["brand", "locale", "look", "motion", "appAccents"],
        });
        use sha2::{Digest, Sha256};
        assert_eq!(
            records[0].payload_digest,
            format!("{:x}", Sha256::digest(expected.to_string().as_bytes()))
        );
        // A refused theme writes nothing.
        assert!(s
            .put_node_theme("admin", &with(|t| t.tokens.brand = "x".into()), None)
            .is_err());
        assert_eq!(partition(&s).len(), 1);
    }

    #[tokio::test]
    async fn font_put_refuses_bad_magic_bundled_family_bad_slug_weight_style() {
        let w = world();
        let cases = [
            (
                font_path("acme-text", "Acme Sans", "400", "normal"),
                b"plain text".to_vec(),
            ),
            (
                font_path("acme-bundled", "Hanken Grotesk", "400", "normal"),
                WOFF2.to_vec(),
            ),
            (
                font_path("acme-bundled", "inter", "400", "normal"),
                WOFF2.to_vec(),
            ),
            (
                font_path("Bad_Name", "Acme Sans", "400", "normal"),
                WOFF2.to_vec(),
            ),
            (
                font_path("acme-w", "Acme Sans", "950", "normal"),
                WOFF2.to_vec(),
            ),
            (
                font_path("acme-w", "Acme Sans", "99", "normal"),
                WOFF2.to_vec(),
            ),
            (
                font_path("acme-w", "Acme Sans", "heavy", "normal"),
                WOFF2.to_vec(),
            ),
            (
                font_path("acme-s", "Acme Sans", "400", "oblique"),
                WOFF2.to_vec(),
            ),
            ("/v1/node/theme/fonts/acme-q".to_string(), WOFF2.to_vec()),
        ];
        for (path, body) in cases {
            let (st, _, b) = send(&w, "PUT", &path, &w.admin, Some("k"), body).await;
            assert_eq!(st, StatusCode::BAD_REQUEST, "{path}");
            assert_eq!(json_of(&b)["code"], "InvalidArgument", "{path}");
        }
        assert!(w.store.list_theme_fonts().unwrap().is_empty());
    }

    #[tokio::test]
    async fn font_put_over_2mib_is_413() {
        let w = world();
        let mut body = WOFF2.to_vec();
        body.resize(MAX_FONT_BYTES + 1, 0);
        let path = font_path("acme-big", "Acme Sans", "400", "normal");
        let (st, _, _) = send(&w, "PUT", &path, &w.admin, Some("k"), body.clone()).await;
        assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
        body.truncate(MAX_FONT_BYTES);
        let (st, _, _) = send(&w, "PUT", &path, &w.admin, Some("k"), body).await;
        assert_eq!(st, StatusCode::OK);
    }

    #[tokio::test]
    async fn twenty_fifth_font_is_409() {
        let w = world();
        for i in 1..=MAX_FONTS {
            let path = font_path(&format!("acme-{i:02}"), "Acme Sans", "400", "normal");
            let (st, _, _) = send(&w, "PUT", &path, &w.admin, Some("k"), WOFF2.to_vec()).await;
            assert_eq!(st, StatusCode::OK, "{i}");
        }
        let path = font_path("acme-25", "Acme Sans", "400", "normal");
        let (st, _, b) = send(&w, "PUT", &path, &w.admin, Some("k"), WOFF2.to_vec()).await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(json_of(&b)["code"], "AlreadyExists");
        // Replacing an existing name is still fine at the cap.
        let path = font_path("acme-01", "Acme Sans", "700", "normal");
        let (st, _, _) = send(&w, "PUT", &path, &w.admin, Some("k"), WOFF2.to_vec()).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(w.store.list_theme_fonts().unwrap().len(), MAX_FONTS);
    }

    #[tokio::test]
    async fn font_put_needs_key_and_repeat_stores_once() {
        let w = world();
        w.store
            .set_audit_ledger(Arc::new(vam_telemetry::PartitionedAuditLedger::new()));
        let path = font_path("acme-regular", "Acme Sans", "400", "normal");
        let (st, _, b) = send(&w, "PUT", &path, &w.admin, None, WOFF2.to_vec()).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert_eq!(json_of(&b)["code"], "InvalidArgument");
        let (st, _, _) = send(&w, "PUT", &path, &w.member, Some("k"), WOFF2.to_vec()).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        for _ in 0..2 {
            let (st, _, _) = send(&w, "PUT", &path, &w.admin, Some("same"), WOFF2.to_vec()).await;
            assert_eq!(st, StatusCode::OK);
        }
        assert_eq!(w.store.list_theme_fonts().unwrap().len(), 1);
        assert_eq!(
            partition(&w.store).len(),
            1,
            "a repeat writes no second audit record"
        );
        // Same name, new bytes: replaced, not a second row, audited again.
        let other = [WOFF2, b"more"].concat();
        let (st, _, _) = send(&w, "PUT", &path, &w.admin, Some("new"), other).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(w.store.list_theme_fonts().unwrap().len(), 1);
        assert_eq!(partition(&w.store).len(), 2);
    }

    #[tokio::test]
    async fn font_get_etag_and_404() {
        let w = world();
        let path = font_path("acme-regular", "Acme Sans", "400", "normal");
        let (_, _, b) = send(&w, "PUT", &path, &w.admin, Some("k"), WOFF2.to_vec()).await;
        let digest = format!("{:x}", Sha256::digest(WOFF2));
        let rec = json_of(&b);
        assert_eq!(rec["digest"], digest.as_str());
        assert_eq!(rec["bytes"], WOFF2.len());
        let (st, h, bytes) = send(
            &w,
            "GET",
            "/v1/node/theme/fonts/acme-regular",
            &w.member,
            None,
            vec![],
        )
        .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(bytes, WOFF2);
        assert_eq!(h["etag"].to_str().unwrap(), format!("\"{digest}\""));
        assert_eq!(h["content-type"], "font/woff2");
        assert_eq!(h["x-content-type-options"], "nosniff");
        let (st, _, _) = send(
            &w,
            "GET",
            "/v1/node/theme/fonts/nope",
            &w.member,
            None,
            vec![],
        )
        .await;
        assert_eq!(st, StatusCode::NOT_FOUND);
        let (st, _, b) = send(&w, "GET", "/v1/node/theme/fonts", &w.member, None, vec![]).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(json_of(&b)["fonts"][0]["name"], "acme-regular");
    }

    #[tokio::test]
    async fn font_delete_204_404_and_409_when_used() {
        let w = world();
        let path = font_path("acme-regular", "Acme Sans", "400", "normal");
        send(&w, "PUT", &path, &w.admin, Some("k"), WOFF2.to_vec()).await;
        let theme = with(|t| t.tokens.font_body = "Acme Sans".into());
        let (st, _, b) = send(
            &w,
            "PUT",
            "/v1/node/theme",
            &w.admin,
            Some("k"),
            serde_json::to_vec(&theme).unwrap(),
        )
        .await;
        assert_eq!(st, StatusCode::OK, "{}", String::from_utf8_lossy(&b));
        let del = "/v1/node/theme/fonts/acme-regular";
        let (st, _, _) = send(&w, "DELETE", del, &w.member, None, vec![]).await;
        assert_eq!(st, StatusCode::FORBIDDEN);
        let (st, _, b) = send(&w, "DELETE", del, &w.admin, None, vec![]).await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(json_of(&b)["code"], "AlreadyExists");
        assert_eq!(w.store.list_theme_fonts().unwrap().len(), 1);
        // Replacing it under another family would orphan the token too (PP-R49).
        let renamed = font_path("acme-regular", "Other Sans", "400", "normal");
        let (st, _, _) = send(&w, "PUT", &renamed, &w.admin, Some("k2"), WOFF2.to_vec()).await;
        assert_eq!(st, StatusCode::CONFLICT);
        assert_eq!(w.store.list_theme_fonts().unwrap()[0].family, "Acme Sans");
        send(
            &w,
            "PUT",
            "/v1/node/theme",
            &w.admin,
            Some("k"),
            serde_json::to_vec(&Theme::default()).unwrap(),
        )
        .await;
        let (st, _, _) = send(&w, "DELETE", del, &w.admin, None, vec![]).await;
        assert_eq!(st, StatusCode::NO_CONTENT);
        let (st, _, _) = send(&w, "DELETE", del, &w.admin, None, vec![]).await;
        assert_eq!(st, StatusCode::NOT_FOUND);
    }

    #[test]
    fn font_audit_has_digest() {
        let s = store();
        s.set_audit_ledger(Arc::new(vam_telemetry::PartitionedAuditLedger::new()));
        let font = s
            .put_theme_font("admin", "acme-regular", "Acme Sans", "400", "normal", WOFF2)
            .unwrap();
        s.delete_theme_font("admin", "acme-regular").unwrap();
        let records = partition(&s);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].event_type, "vam.v1.theme.font.put");
        assert_eq!(records[1].event_type, "vam.v1.theme.font.deleted");
        let digest =
            |v: serde_json::Value| format!("{:x}", Sha256::digest(v.to_string().as_bytes()));
        assert_eq!(
            records[0].payload_digest,
            digest(json!({
                "route": "PUT /v1/node/theme/fonts/{name}", "actor": "admin",
                "name": "acme-regular", "family": "Acme Sans", "digest": font.digest,
            }))
        );
        assert_eq!(
            records[1].payload_digest,
            digest(json!({
                "route": "DELETE /v1/node/theme/fonts/{name}", "actor": "admin",
                "name": "acme-regular", "digest": font.digest,
            }))
        );
    }
}
