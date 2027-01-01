//! The six format calls (`money number percent date datetime ago`) and the few words the host
//! templates write (grammar.md section 6, BK-R43).
//!
//! There is no ICU here: a fixed table of 12 languages (`en de fr es it nl pt sv da nb fi pl`)
//! gives separators, symbol position, short month names and the host's own words; any other
//! language tag uses its language part, then `en`. Dates and `ago` are in UTC and read the time
//! only from the caller's `now` (never from a clock).

use serde_json::Value;

/// What a missing or null value shows.
pub(crate) const DASH: &str = "\u{2014}";

const NBSP: &str = "\u{a0}";
const NNBSP: &str = "\u{202f}";

/// Everything one language contributes.
pub(crate) struct Locale {
    pub lang: &'static str,
    group: &'static str,
    dec: &'static str,
    /// Digits before the first group needs this many more than 3 (1: `1,234`; 2: `12.345` only).
    min_group: usize,
    pct_sep: &'static str,
    money_prefix: bool,
    months: [&'static str; 12],
    /// `{d}`, `{mon}`, `{y}`.
    date: &'static str,
    h12: bool,
    /// `[minute, hour, day]` unit words.
    units: [&'static str; 3],
    /// `{n}` and `{u}`.
    past: &'static str,
    future: &'static str,
    just_now: &'static str,
    /// `{t}`.
    updated: &'static str,
    /// `{n}`.
    more: &'static str,
    /// The last line of a list whose question has more rows than the app kept (FA-R48).
    more_rows: &'static str,
    search: &'static str,
    cancel: &'static str,
    /// The question before an action that is asked first, when the page gives no words (FA-R320).
    are_you_sure: &'static str,
    /// What a screen reader calls the menu of an app.
    menu: &'static str,
    /// The button for the screens that a phone has no room for.
    others: &'static str,
    /// The choices of a `Filter` and its lists (AL-R330, R331, R333).
    all: &'static str,
    none: &'static str,
    yes: &'static str,
    no: &'static str,
    /// The x of a pop-up.
    close: &'static str,
    /// `{n}`.
    more_unfiltered: &'static str,
    /// `{n}` and `{total}`.
    points: &'static str,
}

macro_rules! months {
    ($($m:literal),*) => { [$($m),*] };
}

static LOCALES: [Locale; 12] = [
    Locale {
        lang: "en",
        group: ",",
        dec: ".",
        min_group: 1,
        pct_sep: "",
        money_prefix: true,
        months: months![
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"
        ],
        date: "{mon} {d}, {y}",
        h12: true,
        units: ["min", "h", "d"],
        past: "{n} {u} ago",
        future: "in {n} {u}",
        just_now: "just now",
        updated: "Updated {t}",
        more: "and {n} more",
        more_rows: "There are more rows",
        search: "Search",
        cancel: "Cancel",
        are_you_sure: "Are you sure?",
        menu: "Menu",
        others: "More",
        all: "All",
        none: "Nothing here",
        yes: "Yes",
        no: "No",
        close: "Close",
        more_unfiltered: "and {n} more, not in this filter",
        points: "{n} of {total} points",
    },
    Locale {
        lang: "de",
        group: ".",
        dec: ",",
        min_group: 1,
        pct_sep: NBSP,
        money_prefix: false,
        months: months![
            "Jan.",
            "Feb.",
            "M\u{e4}rz",
            "Apr.",
            "Mai",
            "Juni",
            "Juli",
            "Aug.",
            "Sept.",
            "Okt.",
            "Nov.",
            "Dez."
        ],
        date: "{d}. {mon} {y}",
        h12: false,
        units: ["Min.", "Std.", "T."],
        past: "vor {n} {u}",
        future: "in {n} {u}",
        just_now: "gerade eben",
        updated: "Aktualisiert {t}",
        more: "und {n} weitere",
        more_rows: "Es gibt weitere Zeilen",
        search: "Suchen",
        cancel: "Abbrechen",
        are_you_sure: "Sind Sie sicher?",
        menu: "Men\u{fc}",
        others: "Mehr",
        all: "Alle",
        none: "Nichts vorhanden",
        yes: "Ja",
        no: "Nein",
        close: "Schlie\u{df}en",
        more_unfiltered: "und {n} weitere, nicht in diesem Filter",
        points: "{n} von {total} Punkten",
    },
    Locale {
        lang: "fr",
        group: NNBSP,
        dec: ",",
        min_group: 1,
        pct_sep: NNBSP,
        money_prefix: false,
        months: months![
            "janv.",
            "f\u{e9}vr.",
            "mars",
            "avr.",
            "mai",
            "juin",
            "juil.",
            "ao\u{fb}t",
            "sept.",
            "oct.",
            "nov.",
            "d\u{e9}c."
        ],
        date: "{d} {mon} {y}",
        h12: false,
        units: ["min", "h", "j"],
        past: "il y a {n} {u}",
        future: "dans {n} {u}",
        just_now: "\u{e0} l\u{2019}instant",
        updated: "Mis \u{e0} jour {t}",
        more: "et {n} de plus",
        more_rows: "Il y a d\u{2019}autres lignes",
        search: "Rechercher",
        cancel: "Annuler",
        are_you_sure: "Voulez-vous continuer\u{a0}?",
        menu: "Menu",
        others: "Plus",
        all: "Tout",
        none: "Rien ici",
        yes: "Oui",
        no: "Non",
        close: "Fermer",
        more_unfiltered: "et {n} de plus, hors de ce filtre",
        points: "{n} points sur {total}",
    },
    Locale {
        lang: "es",
        group: ".",
        dec: ",",
        min_group: 2,
        pct_sep: NBSP,
        money_prefix: false,
        months: months![
            "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic"
        ],
        date: "{d} {mon} {y}",
        h12: false,
        units: ["min", "h", "d"],
        past: "hace {n} {u}",
        future: "en {n} {u}",
        just_now: "ahora mismo",
        updated: "Actualizado {t}",
        more: "y {n} m\u{e1}s",
        more_rows: "Hay m\u{e1}s filas",
        search: "Buscar",
        cancel: "Cancelar",
        are_you_sure: "¿Seguro que quieres continuar?",
        menu: "Men\u{fa}",
        others: "M\u{e1}s",
        all: "Todo",
        none: "Nada aqu\u{ed}",
        yes: "S\u{ed}",
        no: "No",
        close: "Cerrar",
        more_unfiltered: "y {n} m\u{e1}s, fuera de este filtro",
        points: "{n} de {total} puntos",
    },
    Locale {
        lang: "it",
        group: ".",
        dec: ",",
        min_group: 1,
        pct_sep: "",
        money_prefix: false,
        months: months![
            "gen", "feb", "mar", "apr", "mag", "giu", "lug", "ago", "set", "ott", "nov", "dic"
        ],
        date: "{d} {mon} {y}",
        h12: false,
        units: ["min", "h", "g"],
        past: "{n} {u} fa",
        future: "tra {n} {u}",
        just_now: "adesso",
        updated: "Aggiornato {t}",
        more: "e altri {n}",
        more_rows: "Ci sono altre righe",
        search: "Cerca",
        cancel: "Annulla",
        are_you_sure: "Vuoi continuare?",
        menu: "Menu",
        others: "Altro",
        all: "Tutto",
        none: "Niente qui",
        yes: "S\u{ec}",
        no: "No",
        close: "Chiudi",
        more_unfiltered: "e altri {n}, non in questo filtro",
        points: "{n} di {total} punti",
    },
    Locale {
        lang: "nl",
        group: ".",
        dec: ",",
        min_group: 1,
        pct_sep: "",
        money_prefix: true,
        months: months![
            "jan", "feb", "mrt", "apr", "mei", "jun", "jul", "aug", "sep", "okt", "nov", "dec"
        ],
        date: "{d} {mon} {y}",
        h12: false,
        units: ["min.", "u.", "d."],
        past: "{n} {u} geleden",
        future: "over {n} {u}",
        just_now: "zojuist",
        updated: "Bijgewerkt {t}",
        more: "en {n} meer",
        more_rows: "Er zijn meer rijen",
        search: "Zoeken",
        cancel: "Annuleren",
        are_you_sure: "Weet je het zeker?",
        menu: "Menu",
        others: "Meer",
        all: "Alles",
        none: "Niets hier",
        yes: "Ja",
        no: "Nee",
        close: "Sluiten",
        more_unfiltered: "en {n} meer, niet in dit filter",
        points: "{n} van {total} punten",
    },
    Locale {
        lang: "pt",
        group: ".",
        dec: ",",
        min_group: 1,
        pct_sep: "",
        money_prefix: false,
        months: months![
            "jan.", "fev.", "mar.", "abr.", "mai.", "jun.", "jul.", "ago.", "set.", "out.", "nov.",
            "dez."
        ],
        date: "{d} de {mon} de {y}",
        h12: false,
        units: ["min", "h", "d"],
        past: "h\u{e1} {n} {u}",
        future: "em {n} {u}",
        just_now: "agora mesmo",
        updated: "Atualizado {t}",
        more: "e mais {n}",
        more_rows: "H\u{e1} mais linhas",
        search: "Pesquisar",
        cancel: "Cancelar",
        are_you_sure: "Tem certeza?",
        menu: "Menu",
        others: "Mais",
        all: "Tudo",
        none: "Nada aqui",
        yes: "Sim",
        no: "N\u{e3}o",
        close: "Fechar",
        more_unfiltered: "e mais {n}, fora deste filtro",
        points: "{n} de {total} pontos",
    },
    Locale {
        lang: "sv",
        group: NBSP,
        dec: ",",
        min_group: 1,
        pct_sep: NBSP,
        money_prefix: false,
        months: months![
            "jan.", "feb.", "mars", "apr.", "maj", "juni", "juli", "aug.", "sep.", "okt.", "nov.",
            "dec."
        ],
        date: "{d} {mon} {y}",
        h12: false,
        units: ["min", "tim", "d"],
        past: "f\u{f6}r {n} {u} sedan",
        future: "om {n} {u}",
        just_now: "just nu",
        updated: "Uppdaterad {t}",
        more: "och {n} till",
        more_rows: "Det finns fler rader",
        search: "S\u{f6}k",
        cancel: "Avbryt",
        are_you_sure: "Är du säker?",
        menu: "Meny",
        others: "Mer",
        all: "Alla",
        none: "Inget h\u{e4}r",
        yes: "Ja",
        no: "Nej",
        close: "St\u{e4}ng",
        more_unfiltered: "och {n} till, inte i det h\u{e4}r filtret",
        points: "{n} av {total} punkter",
    },
    Locale {
        lang: "da",
        group: ".",
        dec: ",",
        min_group: 1,
        pct_sep: NBSP,
        money_prefix: false,
        months: months![
            "jan.", "feb.", "mar.", "apr.", "maj", "jun.", "jul.", "aug.", "sep.", "okt.", "nov.",
            "dec."
        ],
        date: "{d}. {mon} {y}",
        h12: false,
        units: ["min.", "t.", "d."],
        past: "for {n} {u} siden",
        future: "om {n} {u}",
        just_now: "lige nu",
        updated: "Opdateret {t}",
        more: "og {n} mere",
        more_rows: "Der er flere r\u{e6}kker",
        search: "S\u{f8}g",
        cancel: "Annuller",
        are_you_sure: "Er du sikker?",
        menu: "Menu",
        others: "Mere",
        all: "Alle",
        none: "Intet her",
        yes: "Ja",
        no: "Nej",
        close: "Luk",
        more_unfiltered: "og {n} mere, ikke i dette filter",
        points: "{n} af {total} punkter",
    },
    Locale {
        lang: "nb",
        group: NBSP,
        dec: ",",
        min_group: 1,
        pct_sep: NBSP,
        money_prefix: false,
        months: months![
            "jan.", "feb.", "mars", "apr.", "mai", "juni", "juli", "aug.", "sep.", "okt.", "nov.",
            "des."
        ],
        date: "{d}. {mon} {y}",
        h12: false,
        units: ["min", "t", "d"],
        past: "for {n} {u} siden",
        future: "om {n} {u}",
        just_now: "akkurat n\u{e5}",
        updated: "Oppdatert {t}",
        more: "og {n} til",
        more_rows: "Det finnes flere rader",
        search: "S\u{f8}k",
        cancel: "Avbryt",
        are_you_sure: "Er du sikker?",
        menu: "Meny",
        others: "Mer",
        all: "Alle",
        none: "Ingenting her",
        yes: "Ja",
        no: "Nei",
        close: "Lukk",
        more_unfiltered: "og {n} til, ikke i dette filteret",
        points: "{n} av {total} punkter",
    },
    Locale {
        lang: "fi",
        group: NBSP,
        dec: ",",
        min_group: 1,
        pct_sep: NBSP,
        money_prefix: false,
        months: months![
            "tammik.",
            "helmik.",
            "maalisk.",
            "huhtik.",
            "toukok.",
            "kes\u{e4}k.",
            "hein\u{e4}k.",
            "elok.",
            "syysk.",
            "lokak.",
            "marrask.",
            "jouluk."
        ],
        date: "{d}. {mon} {y}",
        h12: false,
        units: ["min", "t", "pv"],
        past: "{n} {u} sitten",
        future: "{n} {u} p\u{e4}\u{e4}st\u{e4}",
        just_now: "juuri nyt",
        updated: "P\u{e4}ivitetty {t}",
        more: "ja {n} muuta",
        more_rows: "Rivej\u{e4} on lis\u{e4}\u{e4}",
        search: "Hae",
        cancel: "Peruuta",
        are_you_sure: "Oletko varma?",
        menu: "Valikko",
        others: "Lis\u{e4}\u{e4}",
        all: "Kaikki",
        none: "Ei mit\u{e4}\u{e4}n t\u{e4}\u{e4}ll\u{e4}",
        yes: "Kyll\u{e4}",
        no: "Ei",
        close: "Sulje",
        more_unfiltered: "ja {n} muuta, ei t\u{e4}ss\u{e4} suodattimessa",
        points: "{n} / {total} pistett\u{e4}",
    },
    Locale {
        lang: "pl",
        group: NBSP,
        dec: ",",
        min_group: 2,
        pct_sep: "",
        money_prefix: false,
        months: months![
            "sty",
            "lut",
            "mar",
            "kwi",
            "maj",
            "cze",
            "lip",
            "sie",
            "wrz",
            "pa\u{17a}",
            "lis",
            "gru"
        ],
        date: "{d} {mon} {y}",
        h12: false,
        units: ["min", "godz.", "dn."],
        past: "{n} {u} temu",
        future: "za {n} {u}",
        just_now: "przed chwil\u{105}",
        updated: "Zaktualizowano {t}",
        more: "i {n} wi\u{119}cej",
        more_rows: "Jest wi\u{119}cej wierszy",
        search: "Szukaj",
        cancel: "Anuluj",
        are_you_sure: "Na pewno?",
        menu: "Menu",
        others: "Wi\u{119}cej",
        all: "Wszystkie",
        none: "Nic tu nie ma",
        yes: "Tak",
        no: "Nie",
        close: "Zamknij",
        more_unfiltered: "i {n} wi\u{119}cej, poza tym filtrem",
        points: "{n} z {total} punkt\u{f3}w",
    },
];

/// The language of a tag (`de-DE`, `pt_BR`), lower case, or `en` when it is not a plain tag.
pub(crate) fn lang_of(tag: &str) -> String {
    let head = tag.split(['-', '_']).next().unwrap_or("");
    if !head.is_empty() && head.len() <= 8 && head.chars().all(|c| c.is_ascii_alphabetic()) {
        head.to_ascii_lowercase()
    } else {
        "en".to_string()
    }
}

/// The table row for a tag: its language part, then `en` (also `no` for `nb`, and `nn`).
pub(crate) fn locale(tag: &str) -> &'static Locale {
    let lang = lang_of(tag);
    let lang = match lang.as_str() {
        "no" | "nn" => "nb",
        other => other,
    };
    LOCALES
        .iter()
        .find(|l| l.lang == lang)
        .unwrap_or(&LOCALES[0])
}

/// The language codes of the table.
#[cfg(test)]
pub(crate) fn languages() -> Vec<&'static str> {
    LOCALES.iter().map(|l| l.lang).collect()
}

fn fill(t: &str, parts: &[(&str, &str)]) -> String {
    let mut s = t.to_string();
    for (k, v) in parts {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

impl Locale {
    pub(crate) fn updated(&self, t: &str) -> String {
        fill(self.updated, &[("t", t)])
    }
    pub(crate) fn more(&self, n: usize) -> String {
        fill(self.more, &[("n", &n.to_string())])
    }
    pub(crate) fn more_rows(&self) -> &'static str {
        self.more_rows
    }
    pub(crate) fn search(&self) -> &'static str {
        self.search
    }
    pub(crate) fn are_you_sure(&self) -> &'static str {
        self.are_you_sure
    }
    pub(crate) fn cancel(&self) -> &'static str {
        self.cancel
    }
    pub(crate) fn menu(&self) -> &'static str {
        self.menu
    }
    pub(crate) fn others(&self) -> &'static str {
        self.others
    }
    /// The choice of a `Filter` that leaves nothing out.
    pub(crate) fn all(&self) -> &'static str {
        self.all
    }
    /// What a list says when a choice leaves no row.
    pub(crate) fn none(&self) -> &'static str {
        self.none
    }
    pub(crate) fn yes_or_no(&self, yes: bool) -> &'static str {
        if yes {
            self.yes
        } else {
            self.no
        }
    }
    pub(crate) fn close(&self) -> &'static str {
        self.close
    }
    /// [`Self::more`] in a `Filter`, which finds only the rows that are in the page.
    pub(crate) fn more_unfiltered(&self, n: usize) -> String {
        fill(self.more_unfiltered, &[("n", &n.to_string())])
    }
    pub(crate) fn points(&self, n: usize, total: usize) -> String {
        fill(
            self.points,
            &[("n", &n.to_string()), ("total", &total.to_string())],
        )
    }
}

// ---- numbers

fn group_digits(int: &str, l: &Locale) -> String {
    if int.len() < 3 + l.min_group {
        return int.to_string();
    }
    let mut out = String::new();
    let first = int.len() % 3;
    if first > 0 {
        out.push_str(&int[..first]);
    }
    let mut i = first;
    while i < int.len() {
        if !out.is_empty() {
            out.push_str(l.group);
        }
        out.push_str(&int[i..i + 3]);
        i += 3;
    }
    out
}

/// `v` (not negative) to `frac` fraction digits, a half rounding up (as `Intl.NumberFormat` does),
/// read from the shortest decimal form of the number.
fn round_half_up(v: f64, frac: usize) -> String {
    let s = format!("{v}");
    let (int, f) = match s.split_once('.') {
        Some((i, f)) => (i.to_string(), f.to_string()),
        None => (s, String::new()),
    };
    if f.len() <= frac {
        let mut f = f;
        while f.len() < frac {
            f.push('0');
        }
        return if frac == 0 { int } else { format!("{int}.{f}") };
    }
    let up = f.as_bytes()[frac] >= b'5';
    let mut digits: Vec<u8> = format!("{int}{}", &f[..frac]).into_bytes();
    if up {
        let mut i = digits.len();
        loop {
            if i == 0 {
                digits.insert(0, b'1');
                break;
            }
            i -= 1;
            if digits[i] == b'9' {
                digits[i] = b'0';
            } else {
                digits[i] += 1;
                break;
            }
        }
    }
    let all = String::from_utf8(digits).unwrap_or_default();
    let cut = all.len() - frac;
    if frac == 0 {
        all
    } else {
        format!("{}.{}", &all[..cut], &all[cut..])
    }
}

/// `v` with the locale's separators, between `min_frac` and `max_frac` fraction digits.
pub(crate) fn number_with(l: &Locale, v: f64, min_frac: usize, max_frac: usize) -> String {
    if !v.is_finite() {
        return DASH.to_string();
    }
    let max_frac = max_frac.min(6);
    let min_frac = min_frac.min(max_frac);
    let s = round_half_up(v.abs(), max_frac);
    let (int, mut frac) = match s.split_once('.') {
        Some((i, f)) => (i.to_string(), f.to_string()),
        None => (s.clone(), String::new()),
    };
    while frac.len() > min_frac && frac.ends_with('0') {
        frac.pop();
    }
    let zero = int.chars().all(|c| c == '0') && frac.chars().all(|c| c == '0');
    let mut out = String::new();
    if v < 0.0 && !zero {
        out.push('-');
    }
    out.push_str(&group_digits(&int, l));
    if !frac.is_empty() {
        out.push_str(l.dec);
        out.push_str(&frac);
    }
    out
}

/// `number(v)`: whole numbers with no fraction, others up to 2 digits; `number(v, n)`: exactly n.
pub(crate) fn number(l: &Locale, v: f64, digits: Option<usize>) -> String {
    match digits {
        Some(d) => number_with(l, v, d, d),
        None => number_with(l, v, 0, 2),
    }
}

/// `percent(v)`: `v` is a fraction. Whole percents show no fraction, others up to 1 digit.
pub(crate) fn percent(l: &Locale, v: f64, digits: Option<usize>) -> String {
    let p = v * 100.0;
    let body = match digits {
        Some(d) => number_with(l, p, d, d),
        None => number_with(l, p, 0, 1),
    };
    if body == DASH {
        return body;
    }
    format!("{body}{}%", l.pct_sep)
}

fn currency_digits(code: &str) -> usize {
    match code {
        "JPY" | "KRW" | "VND" | "CLP" | "ISK" | "UGX" | "XAF" | "XOF" | "PYG" | "RWF" => 0,
        "BHD" | "KWD" | "OMR" | "JOD" | "TND" => 3,
        _ => 2,
    }
}

fn currency_symbol(code: &str) -> String {
    match code {
        "EUR" => "\u{20ac}",
        "USD" => "$",
        "GBP" => "\u{a3}",
        "JPY" => "\u{a5}",
        "INR" => "\u{20b9}",
        "KRW" => "\u{20a9}",
        "BRL" => "R$",
        "CNY" => "CN\u{a5}",
        "CAD" => "CA$",
        "AUD" => "A$",
        "NZD" => "NZ$",
        "MXN" => "MX$",
        "HKD" => "HK$",
        "ILS" => "\u{20aa}",
        "VND" => "\u{20ab}",
        "PLN" => "z\u{142}",
        "SEK" | "NOK" | "DKK" => "kr",
        "CZK" => "K\u{10d}",
        other => return other.to_string(),
    }
    .to_string()
}

/// `money(v)` in the theme currency, or `money(v, "USD")`.
pub(crate) fn money(l: &Locale, v: f64, code: &str) -> String {
    let d = currency_digits(code);
    let body = number_with(l, v.abs(), d, d);
    if body == DASH {
        return body;
    }
    let sym = currency_symbol(code);
    let neg = v < 0.0 && body.chars().any(|c| c.is_ascii_digit() && c != '0');
    let sign = if neg { "-" } else { "" };
    let words = sym.chars().all(|c| c.is_ascii_alphabetic());
    if l.money_prefix {
        let gap = if words { NBSP } else { "" };
        // nl writes a space after the symbol; the others do not.
        let gap = if l.lang == "nl" { NBSP } else { gap };
        format!("{sign}{sym}{gap}{body}")
    } else {
        format!("{sign}{body}{NBSP}{sym}")
    }
}

// ---- dates

/// Days since 1970-01-01 of a civil date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `(year, month, day)` of a day count since 1970-01-01.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
                29
            } else {
                28
            }
        }
    }
}

fn digits(s: &str, n: usize) -> Option<i64> {
    (s.len() == n && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok())?
}

/// Seconds since the epoch (UTC) of an ISO date or datetime string, or a number of seconds (or
/// milliseconds, from 1e11 up).
pub(crate) fn parse_time(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => {
            let x = n.as_f64()?;
            if !x.is_finite() || x.abs() > 1e15 {
                return None;
            }
            Some(if x.abs() >= 1e11 {
                (x / 1000.0).floor() as i64
            } else {
                x.floor() as i64
            })
        }
        Value::String(s) => parse_iso(s.trim()),
        _ => None,
    }
}

fn parse_iso(s: &str) -> Option<i64> {
    if !s.is_ascii() || s.len() < 10 {
        return None;
    }
    let y = digits(&s[0..4], 4)?;
    let m = digits(&s[5..7], 2)?;
    let d = digits(&s[8..10], 2)?;
    if &s[4..5] != "-" || &s[7..8] != "-" || !(1..=12).contains(&m) {
        return None;
    }
    if d < 1 || d > days_in_month(y, m) {
        return None;
    }
    let mut secs = days_from_civil(y, m, d) * 86_400;
    let rest = &s[10..];
    if rest.is_empty() {
        return Some(secs);
    }
    let rest = rest.strip_prefix('T').or_else(|| rest.strip_prefix(' '))?;
    if rest.len() < 5 || &rest[2..3] != ":" {
        return None;
    }
    let hh = digits(&rest[0..2], 2)?;
    let mm = digits(&rest[3..5], 2)?;
    if hh > 23 || mm > 59 {
        return None;
    }
    secs += hh * 3600 + mm * 60;
    let mut tail = &rest[5..];
    if let Some(t) = tail.strip_prefix(':') {
        if t.len() < 2 {
            return None;
        }
        let ss = digits(&t[0..2], 2)?;
        if ss > 60 {
            return None;
        }
        secs += ss;
        tail = &t[2..];
        if let Some(f) = tail.strip_prefix('.') {
            let n = f.bytes().take_while(u8::is_ascii_digit).count();
            if n == 0 {
                return None;
            }
            tail = &f[n..];
        }
    }
    match tail {
        "" | "Z" | "z" => Some(secs),
        _ => {
            let sign = match tail.as_bytes()[0] {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let off = tail[1..].replace(':', "");
            if off.len() != 4 {
                return None;
            }
            let oh = digits(&off[0..2], 2)?;
            let om = digits(&off[2..4], 2)?;
            if oh > 23 || om > 59 {
                return None;
            }
            Some(secs - sign * (oh * 3600 + om * 60))
        }
    }
}

fn plain_date(l: &Locale, t: i64) -> String {
    let (y, m, d) = civil_from_days(t.div_euclid(86_400));
    fill(
        l.date,
        &[
            ("d", &d.to_string()),
            ("mon", l.months[(m - 1) as usize]),
            ("y", &y.to_string()),
        ],
    )
}

fn clock(l: &Locale, t: i64) -> String {
    let s = t.rem_euclid(86_400);
    let (h, m) = (s / 3600, (s % 3600) / 60);
    if l.h12 {
        let (h12, ap) = match h {
            0 => (12, "AM"),
            1..=11 => (h, "AM"),
            12 => (12, "PM"),
            _ => (h - 12, "PM"),
        };
        format!("{h12}:{m:02}{NBSP}{ap}")
    } else {
        format!("{h:02}:{m:02}")
    }
}

// ---- the categories of a chart that are times (FA-R303)

/// Categories that are all months (`2026-07`), all days, or all days with a time, in UTC.
pub(crate) struct ChartDates {
    kind: DateKind,
    times: Vec<i64>,
    one_day: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum DateKind {
    Month,
    Day,
    Time,
}

/// `None` when one category is something else: then all stay as they are written.
pub(crate) fn chart_dates(cats: &[String]) -> Option<ChartDates> {
    let read = |s: &str| {
        let (kind, t) = match s.len() {
            7 => (DateKind::Month, parse_iso(&format!("{s}-01"))?),
            10 => (DateKind::Day, parse_iso(s)?),
            _ => (DateKind::Time, parse_iso(s)?),
        };
        Some((kind, t))
    };
    let all: Vec<(DateKind, i64)> = cats.iter().map(|c| read(c)).collect::<Option<_>>()?;
    let kind = all.first()?.0;
    if all.iter().any(|(k, _)| *k != kind) {
        return None;
    }
    let times: Vec<i64> = all.iter().map(|(_, t)| *t).collect();
    let one_day = times
        .iter()
        .all(|t| t.div_euclid(86_400) == times[0].div_euclid(86_400));
    Some(ChartDates {
        kind,
        times,
        one_day,
    })
}

impl ChartDates {
    fn civil(&self, i: usize) -> (i64, i64, i64) {
        civil_from_days(self.times[i].div_euclid(86_400))
    }

    pub(crate) fn year(&self, i: usize) -> i64 {
        self.civil(i).0
    }

    /// Whether an axis label says the year at all: not when it is only a time of one day.
    pub(crate) fn has_years(&self) -> bool {
        !(self.kind == DateKind::Time && self.one_day)
    }

    /// The label under the axis: `Jul`, `12 Jul`, `12 Jul 14:00` or `14:00`.
    pub(crate) fn short(&self, l: &Locale, i: usize, with_year: bool) -> String {
        let (y, m, d) = self.civil(i);
        let time = hours(self.times[i]);
        if !self.has_years() {
            return time;
        }
        let mon = l.months[(m - 1) as usize];
        let day = || match (l.lang, with_year) {
            ("en", false) => format!("{d} {mon}"),
            ("en", true) => format!("{d} {mon} {y}"),
            (_, true) => fill(
                l.date,
                &[("d", &d.to_string()), ("mon", mon), ("y", &y.to_string())],
            ),
            // The same pattern without its year, and without the word before it.
            (_, false) => fill(
                l.date.trim_end_matches("{y}").trim_end(),
                &[("d", &d.to_string()), ("mon", mon)],
            )
            .trim_end_matches(" de")
            .to_string(),
        };
        match self.kind {
            DateKind::Month if with_year => format!("{mon} {y}"),
            DateKind::Month => mon.to_string(),
            DateKind::Day => day(),
            DateKind::Time => format!("{} {time}", day()),
        }
    }

    /// The name in full, for the value card: `July 2026`, `12 July 2026, 14:00`.
    pub(crate) fn full(&self, l: &Locale, i: usize) -> String {
        let (y, m, d) = self.civil(i);
        let month = long_month(l.lang, m, self.kind != DateKind::Month);
        let of = matches!(l.lang, "es" | "pt");
        if self.kind == DateKind::Month {
            let gap = if of { " de " } else { " " };
            return format!("{month}{gap}{y}");
        }
        let day = match l.lang {
            "de" | "da" | "nb" | "fi" => format!("{d}. {month} {y}"),
            "es" | "pt" => format!("{d} de {month} de {y}"),
            _ => format!("{d} {month} {y}"),
        };
        match self.kind {
            DateKind::Time => format!("{day}, {}", hours(self.times[i])),
            _ => day,
        }
    }
}

fn hours(t: i64) -> String {
    let s = t.rem_euclid(86_400);
    format!("{:02}:{:02}", s / 3600, (s % 3600) / 60)
}

/// The month names in full. `dated` is the form after a day number, where a language has its own.
fn long_month(lang: &str, m: i64, dated: bool) -> String {
    let names = match lang {
        "de" => "Januar Februar M\u{e4}rz April Mai Juni Juli August September Oktober November Dezember",
        "fr" => "janvier f\u{e9}vrier mars avril mai juin juillet ao\u{fb}t septembre octobre novembre d\u{e9}cembre",
        "es" => "enero febrero marzo abril mayo junio julio agosto septiembre octubre noviembre diciembre",
        "it" => "gennaio febbraio marzo aprile maggio giugno luglio agosto settembre ottobre novembre dicembre",
        "nl" => "januari februari maart april mei juni juli augustus september oktober november december",
        "pt" => "janeiro fevereiro mar\u{e7}o abril maio junho julho agosto setembro outubro novembro dezembro",
        "sv" => "januari februari mars april maj juni juli augusti september oktober november december",
        "da" => "januar februar marts april maj juni juli august september oktober november december",
        "nb" => "januar februar mars april mai juni juli august september oktober november desember",
        "fi" => "tammikuu helmikuu maaliskuu huhtikuu toukokuu kes\u{e4}kuu hein\u{e4}kuu elokuu syyskuu lokakuu marraskuu joulukuu",
        "pl" if dated => "stycznia lutego marca kwietnia maja czerwca lipca sierpnia wrze\u{15b}nia pa\u{17a}dziernika listopada grudnia",
        "pl" => "stycze\u{144} luty marzec kwiecie\u{144} maj czerwiec lipiec sierpie\u{144} wrzesie\u{144} pa\u{17a}dziernik listopad grudzie\u{144}",
        _ => "January February March April May June July August September October November December",
    };
    let name = names.split(' ').nth((m - 1) as usize).unwrap_or("");
    let end = if lang == "fi" && dated { "ta" } else { "" };
    format!("{name}{end}")
}

/// `date(v)`; a value that is not a date shows as its own text.
pub(crate) fn date(l: &Locale, v: &Value) -> String {
    match parse_time(v) {
        Some(t) => plain_date(l, t),
        None => raw(v),
    }
}

/// `datetime(v)`, in UTC.
pub(crate) fn datetime(l: &Locale, v: &Value) -> String {
    match parse_time(v) {
        Some(t) => format!("{}, {} UTC", plain_date(l, t), clock(l, t)),
        None => raw(v),
    }
}

/// `ago(v)` from `now` (UTC seconds): minutes, hours and days up to 30 days, then the date.
pub(crate) fn ago(l: &Locale, v: &Value, now: i64) -> String {
    let Some(t) = parse_time(v) else {
        return raw(v);
    };
    let diff = now - t;
    let abs = diff.abs();
    if abs < 60 {
        return l.just_now.to_string();
    }
    let (n, u) = if abs < 3600 {
        (abs / 60, l.units[0])
    } else if abs < 86_400 {
        (abs / 3600, l.units[1])
    } else if abs < 30 * 86_400 {
        (abs / 86_400, l.units[2])
    } else {
        return plain_date(l, t);
    };
    fill(
        if diff >= 0 { l.past } else { l.future },
        &[("n", &n.to_string()), ("u", u)],
    )
}

fn raw(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => DASH.to_string(),
        _ => DASH.to_string(),
    }
}

/// The plain text of a data value that has no format call: integers as they are, other numbers
/// to 6 digits with no trailing zeros, text as is, `—` for null, lists and maps.
pub(crate) fn plain(v: &Value) -> String {
    match v {
        Value::Null | Value::Array(_) | Value::Object(_) => DASH.to_string(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else {
                let f = n.as_f64().unwrap_or(0.0);
                if !f.is_finite() {
                    return DASH.to_string();
                }
                let s = format!("{f:.6}");
                s.trim_end_matches('0').trim_end_matches('.').to_string()
            }
        }
    }
}

/// A number out of a data value: a number, or text that reads as one.
pub(crate) fn as_number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok().filter(|f| f.is_finite()),
        _ => None,
    }
}

/// A short axis label: `1.2k`, `3M`, or the number as is.
pub(crate) fn compact(l: &Locale, v: f64) -> String {
    let a = v.abs();
    let (div, suffix) = if a >= 1e9 {
        (1e9, "B")
    } else if a >= 1e6 {
        (1e6, "M")
    } else if a >= 1e4 {
        (1e3, "k")
    } else {
        (1.0, "")
    };
    format!(
        "{}{suffix}",
        number_with(l, v / div, 0, if div > 1.0 { 1 } else { 2 })
    )
}
