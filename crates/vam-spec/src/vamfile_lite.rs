//! Vamfile Lite (`vamfile-lite/1`): the declarative recipe a node builds an image from.
//!
//! One stage, no `RUN`. Every line is also valid full Vamfile (design `vam-image.md` §3.3,
//! locked decision 10). This module only reads and checks the text; it fetches nothing and
//! runs nothing. The CLI (`vam image check`), the node's import and marketplace CI all call
//! [`parse`], so a recipe means the same thing everywhere.
//!
//! ```text
//! # syntax=vamfile-lite/1
//! FROM vam/python:1
//! RUNTIME java@21
//! PACKAGES apt postgresql-client poppler-utils
//! PACKAGES pip pdfplumber==0.11.4
//! VM min-vcpu=1 min-memory=1024
//! TEST pdftotext -v && psql --version
//! ```

use std::collections::BTreeSet;
use std::fmt;

/// The syntax line every recipe starts with.
pub const SYNTAX: &str = "vamfile-lite/1";

/// Runtimes a recipe may declare: VAM's maintained set.
pub const RUNTIMES: [&str; 3] = ["python", "node", "java"];

/// Directives that exist in the full Vamfile but not in Lite, with why.
const REFUSED: [(&str, &str); 13] = [
    (
        "RUN",
        "Lite runs no author code; use PACKAGES or a curated FROM image",
    ),
    ("ARG", "Lite has no build arguments"),
    ("SECRET", "Lite builds take no secrets"),
    ("BUILD_EGRESS", "Lite builds reach the package mirrors only"),
    ("USER", "the guest user is set by VAM"),
    ("WORKDIR", "the guest working directory is set by VAM"),
    ("ENTRYPOINT", "PID 1 is always vam-runtime"),
    ("CMD", "PID 1 is always vam-runtime"),
    ("EXPOSE", "guests open no ports"),
    ("VOLUME", "drives are attached by the node"),
    ("HEALTHCHECK", "the node checks a guest itself"),
    ("ONBUILD", "Lite has one stage"),
    ("WARM", "WARM snapshots are not part of Lite"),
];

/// Destinations `COPY` may not write under: VAM's own files, pseudo filesystems and mount points.
const COPY_DENIED: [&str; 9] = [
    "/sbin",
    "/etc/vam",
    "/usr/lib/vam",
    "/proc",
    "/sys",
    "/dev",
    "/tmp",
    "/work",
    "/mnt",
];

/// A problem on one line of a recipe. `line` is 1-based and names the directive's first line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VamfileError {
    pub line: usize,
    pub message: String,
}

impl fmt::Display for VamfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Vamfile line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for VamfileError {}

/// `vam/python:1`: namespace, name and major version of a VAM image.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ImageName {
    pub namespace: String,
    pub name: String,
    pub major: u32,
}

impl fmt::Display for ImageName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}:{}", self.namespace, self.name, self.major)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Manager {
    Apt,
    Pip,
    Npm,
}

impl Manager {
    pub fn as_str(self) -> &'static str {
        match self {
            Manager::Apt => "apt",
            Manager::Pip => "pip",
            Manager::Npm => "npm",
        }
    }
}

/// One package. `version` is always set for pip and npm (exact); apt may leave it to the lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub manager: Manager,
    pub name: String,
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runtime {
    pub name: String,
    pub major: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    pub src: String,
    pub dest: String,
}

/// The floor from the `VM` line. The host still picks the size (design decision 11).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VmFloor {
    pub min_vcpu: Option<u32>,
    pub min_memory_mib: Option<u32>,
}

/// A recipe that passed the grammar and its literal checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipe {
    pub from: ImageName,
    pub runtimes: Vec<Runtime>,
    pub packages: Vec<Package>,
    pub copies: Vec<Copy>,
    pub env: Vec<(String, String)>,
    pub labels: Vec<(String, String)>,
    pub vm: VmFloor,
    pub tests: Vec<String>,
}

impl Recipe {
    /// `FROM` must name a curated `vam/*` image or an image released in the same marketplace.
    /// `released` says whether the marketplace holds that image (the caller knows).
    pub fn check_from(&self, released: impl Fn(&ImageName) -> bool) -> Result<(), String> {
        if self.from.namespace == "vam" || released(&self.from) {
            Ok(())
        } else {
            Err(format!(
                "FROM {} is neither a VAM image (vam/*) nor an image released in this marketplace",
                self.from
            ))
        }
    }
}

/// Reads and checks a recipe. Every problem found is returned, not only the first.
pub fn parse(text: &str) -> Result<Recipe, Vec<VamfileError>> {
    let mut errors = Vec::new();
    let mut err = |line: usize, message: String| errors.push(VamfileError { line, message });

    let directives = logical_lines(text);
    let mut it = directives.iter().peekable();

    // The syntax line comes first (blank lines may precede it).
    match it.peek() {
        Some(d) if d.syntax.is_some() => {
            let v = d.syntax.as_deref().unwrap_or_default();
            if v != SYNTAX {
                err(
                    d.line,
                    format!("syntax '{v}' is not supported; write `# syntax={SYNTAX}`"),
                );
            }
            it.next();
        }
        _ => err(1, format!("the first line must be `# syntax={SYNTAX}`")),
    }

    let mut from: Option<ImageName> = None;
    let mut runtimes: Vec<Runtime> = Vec::new();
    let mut packages: Vec<Package> = Vec::new();
    let mut copies: Vec<Copy> = Vec::new();
    let mut env: Vec<(String, String)> = Vec::new();
    let mut labels: Vec<(String, String)> = Vec::new();
    let mut vm: Option<VmFloor> = None;
    let mut tests: Vec<String> = Vec::new();
    let mut seen_directive = false;

    for d in it {
        let Some(word) = d.word.as_deref() else {
            continue;
        };
        let rest = d.rest.as_str();
        if let Some((_, why)) = REFUSED.iter().find(|(n, _)| *n == word) {
            err(
                d.line,
                format!("`{word}` is not allowed in Vamfile Lite: {why}"),
            );
            continue;
        }
        if word != "FROM" && !seen_directive {
            err(d.line, "the first directive must be FROM".into());
        }
        seen_directive = true;
        match word {
            "FROM" => {
                if from.is_some() {
                    err(d.line, "FROM appears once: Lite has one stage".into());
                } else {
                    match parse_image(rest) {
                        Ok(i) => from = Some(i),
                        Err(m) => err(d.line, m),
                    }
                }
            }
            "RUNTIME" => match parse_runtime(rest) {
                Ok(r) => {
                    if runtimes.iter().any(|x| x.name == r.name) {
                        err(d.line, format!("RUNTIME {} is declared twice", r.name));
                    } else {
                        runtimes.push(r);
                    }
                }
                Err(m) => err(d.line, m),
            },
            "PACKAGES" => match parse_packages(rest) {
                Ok(list) => {
                    for p in list {
                        if packages
                            .iter()
                            .any(|x| x.manager == p.manager && x.name == p.name)
                        {
                            err(
                                d.line,
                                format!(
                                    "package {} {} is listed twice",
                                    p.manager.as_str(),
                                    p.name
                                ),
                            );
                        } else {
                            packages.push(p);
                        }
                    }
                }
                Err(m) => err(d.line, m),
            },
            "COPY" => match parse_copy(rest) {
                Ok(c) => copies.push(c),
                Err(m) => err(d.line, m),
            },
            "ENV" => match parse_pairs(rest, "ENV", is_env_key) {
                Ok(list) => {
                    for (k, v) in list {
                        if k == "LD_PRELOAD" || k.starts_with("VAM_") || k.starts_with("VAMD_") {
                            err(d.line, format!("ENV {k} is reserved"));
                        } else if env.iter().any(|(x, _)| *x == k) {
                            err(d.line, format!("ENV {k} is set twice"));
                        } else {
                            env.push((k, v));
                        }
                    }
                }
                Err(m) => err(d.line, m),
            },
            "LABEL" => match parse_pairs(rest, "LABEL", is_label_key) {
                Ok(list) => labels.extend(list),
                Err(m) => err(d.line, m),
            },
            "VM" => {
                if vm.is_some() {
                    err(d.line, "VM appears once".into());
                } else {
                    match parse_vm(rest) {
                        Ok(v) => vm = Some(v),
                        Err(m) => err(d.line, m),
                    }
                }
            }
            "TEST" => {
                if rest.is_empty() {
                    err(d.line, "TEST needs a command".into());
                } else {
                    tests.push(rest.to_string());
                }
            }
            other => err(d.line, format!("unknown directive `{other}`")),
        }
    }

    if from.is_none() {
        err(1, "a recipe needs exactly one FROM".into());
    }
    if tests.is_empty() {
        err(
            1,
            "a recipe needs at least one TEST: an image with no test is never admitted".into(),
        );
    }
    match (errors.is_empty(), from) {
        (true, Some(from)) => Ok(Recipe {
            from,
            runtimes,
            packages,
            copies,
            env,
            labels,
            vm: vm.unwrap_or_default(),
            tests,
        }),
        _ => Err(errors),
    }
}

// ---- lines ------------------------------------------------------------------------------------

struct Logical {
    line: usize,
    /// `# syntax=…` value, when this line is the syntax directive.
    syntax: Option<String>,
    word: Option<String>,
    rest: String,
}

/// Joins `\` continuations, drops blanks and comments, keeps the syntax line.
fn logical_lines(text: &str) -> Vec<Logical> {
    let mut out = Vec::new();
    let mut pending: Option<(usize, String)> = None;
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let line = raw.trim();
        let (start, mut buf) = pending.take().unwrap_or((n, String::new()));
        if buf.is_empty() && line.is_empty() {
            continue;
        }
        if buf.is_empty() {
            if let Some(v) = line
                .strip_prefix("# syntax=")
                .or_else(|| line.strip_prefix("#syntax="))
            {
                out.push(Logical {
                    line: n,
                    syntax: Some(v.trim().to_string()),
                    word: None,
                    rest: String::new(),
                });
                continue;
            }
            if line.starts_with('#') {
                continue;
            }
        }
        if let Some(head) = line.strip_suffix('\\') {
            buf.push_str(head.trim_end());
            buf.push(' ');
            pending = Some((start, buf));
            continue;
        }
        buf.push_str(line);
        let buf = buf.trim().to_string();
        let (word, rest) = match buf.split_once(char::is_whitespace) {
            Some((w, r)) => (w.to_string(), r.trim().to_string()),
            None => (buf.clone(), String::new()),
        };
        out.push(Logical {
            line: start,
            syntax: None,
            word: Some(word),
            rest,
        });
    }
    if let Some((start, buf)) = pending {
        let buf = buf.trim().to_string();
        let (word, rest) = match buf.split_once(char::is_whitespace) {
            Some((w, r)) => (w.to_string(), r.trim().to_string()),
            None => (buf.clone(), String::new()),
        };
        out.push(Logical {
            line: start,
            syntax: None,
            word: Some(word),
            rest,
        });
    }
    out
}

// ---- directives -------------------------------------------------------------------------------

fn slug(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn parse_image(arg: &str) -> Result<ImageName, String> {
    let bad = || format!("FROM '{arg}' must look like 'vam/python:1' (namespace/name:major)");
    let (name, tag) = arg.rsplit_once(':').ok_or_else(bad)?;
    let major: u32 = tag.parse().map_err(|_| bad())?;
    let mut parts = name.split('/');
    let (Some(ns), Some(leaf), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(bad());
    };
    if !slug(ns) || !slug(leaf) {
        return Err(bad());
    }
    Ok(ImageName {
        namespace: ns.into(),
        name: leaf.into(),
        major,
    })
}

fn parse_runtime(arg: &str) -> Result<Runtime, String> {
    let bad = || format!("RUNTIME '{arg}' must look like 'java@21' (name@major)");
    let (name, major) = arg.split_once('@').ok_or_else(bad)?;
    if !RUNTIMES.contains(&name) {
        return Err(format!(
            "RUNTIME {name} is not in VAM's maintained set ({})",
            RUNTIMES.join(", ")
        ));
    }
    let major: u32 = major.parse().map_err(|_| bad())?;
    Ok(Runtime {
        name: name.into(),
        major,
    })
}

fn parse_packages(arg: &str) -> Result<Vec<Package>, String> {
    let mut words = arg.split_whitespace();
    let manager = match words.next() {
        Some("apt") => Manager::Apt,
        Some("pip") => Manager::Pip,
        Some("npm") => Manager::Npm,
        Some(other) => {
            return Err(format!(
                "PACKAGES manager '{other}' must be apt, pip or npm"
            ))
        }
        None => return Err("PACKAGES needs a manager (apt, pip or npm) and packages".into()),
    };
    let mut out = Vec::new();
    for w in words {
        out.push(parse_package(manager, w)?);
    }
    if out.is_empty() {
        return Err(format!("PACKAGES {} names no package", manager.as_str()));
    }
    Ok(out)
}

fn version_chars(v: &str, extra: &str) -> bool {
    !v.is_empty()
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

fn parse_package(manager: Manager, w: &str) -> Result<Package, String> {
    match manager {
        Manager::Apt => {
            let (name, version) = match w.split_once('=') {
                Some((n, v)) => (n, Some(v)),
                None => (w, None),
            };
            let name_ok = name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "+.-".contains(c));
            if !name_ok {
                return Err(format!(
                    "apt package '{name}': Debian names use lowercase letters, digits and + . -"
                ));
            }
            if let Some(v) = version {
                if !version_chars(v, ".+~:-") {
                    return Err(format!(
                        "apt package {name}: version '{v}' must be an exact Debian version"
                    ));
                }
            }
            Ok(Package {
                manager,
                name: name.into(),
                version: version.map(String::from),
            })
        }
        Manager::Pip => {
            let (name, version) = w.split_once("==").ok_or_else(|| {
                format!("pip package '{w}' must pin an exact version with == (wheels only, hashed by the lock)")
            })?;
            if !version_chars(name, "._-")
                || !name
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric())
            {
                return Err(format!("pip package '{name}' is not a valid project name"));
            }
            if !version_chars(version, ".!+_-")
                || !version.chars().next().is_some_and(|c| c.is_ascii_digit())
            {
                return Err(format!(
                    "pip package {name}: '{version}' is not an exact version"
                ));
            }
            Ok(Package {
                manager,
                name: name.into(),
                version: Some(version.into()),
            })
        }
        Manager::Npm => {
            // `@scope/name@1.2.3` or `name@1.2.3`: the version follows the last '@' after position 0.
            let at = w
                .char_indices()
                .skip(1)
                .filter(|(_, c)| *c == '@')
                .map(|(i, _)| i)
                .last();
            let Some(at) = at else {
                return Err(format!(
                    "npm package '{w}' must pin an exact version: name@1.2.3"
                ));
            };
            let (name, version) = (&w[..at], &w[at + 1..]);
            let name_ok = !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "@/._-".contains(c));
            if !name_ok {
                return Err(format!("npm package '{name}' is not a valid package name"));
            }
            if !version_chars(version, ".+-")
                || !version.chars().next().is_some_and(|c| c.is_ascii_digit())
            {
                return Err(format!(
                    "npm package {name}: '{version}' is not an exact version (no ranges)"
                ));
            }
            Ok(Package {
                manager,
                name: name.into(),
                version: Some(version.into()),
            })
        }
    }
}

fn parse_copy(arg: &str) -> Result<Copy, String> {
    let parts: Vec<&str> = arg.split_whitespace().collect();
    let [src, dest] = parts.as_slice() else {
        return Err(
            "COPY takes a source and a destination: COPY files/a.pem /usr/local/share/a.pem".into(),
        );
    };
    if src.starts_with('/')
        || src.split('/').any(|c| c == ".." || c.is_empty())
        || src.contains(['*', '?', '['])
    {
        return Err(format!(
            "COPY source '{src}' must be a plain relative file inside the recipe directory"
        ));
    }
    if !dest.starts_with('/')
        || dest.split('/').skip(1).any(|c| c == ".." || c == ".")
        || dest.contains("//")
    {
        return Err(format!(
            "COPY destination '{dest}' must be a normalised absolute path"
        ));
    }
    if let Some(d) = COPY_DENIED
        .iter()
        .find(|d| dest == *d || dest.starts_with(&format!("{d}/")))
    {
        return Err(format!(
            "COPY destination '{dest}' is under {d}, which the node owns"
        ));
    }
    Ok(Copy {
        src: (*src).into(),
        dest: (*dest).into(),
    })
}

fn is_env_key(k: &str) -> bool {
    k.chars()
        .next()
        .is_some_and(|c| c.is_ascii_uppercase() || c == '_')
        && k.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn is_label_key(k: &str) -> bool {
    !k.is_empty()
        && k.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || ".-_".contains(c))
}

/// `KEY=value` words. Values are literal: no quotes, no `$` expansion, no secrets.
fn parse_pairs(
    arg: &str,
    what: &str,
    key_ok: fn(&str) -> bool,
) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for w in arg.split_whitespace() {
        let (k, v) = w
            .split_once('=')
            .ok_or_else(|| format!("{what} '{w}' must look like KEY=value"))?;
        if !key_ok(k) {
            return Err(format!("{what} key '{k}' is not valid"));
        }
        if v.contains('$') || v.contains('`') {
            return Err(format!("{what} {k}: values are literal, with no expansion"));
        }
        if looks_like_secret(v) {
            return Err(format!(
                "{what} {k}: the value looks like a secret; recipes carry none"
            ));
        }
        out.push((k.to_string(), v.to_string()));
    }
    if out.is_empty() {
        return Err(format!("{what} needs KEY=value"));
    }
    Ok(out)
}

fn parse_vm(arg: &str) -> Result<VmFloor, String> {
    let mut vm = VmFloor::default();
    let mut any = false;
    for w in arg.split_whitespace() {
        any = true;
        let (k, v) = w
            .split_once('=')
            .ok_or_else(|| format!("VM '{w}' must look like min-vcpu=1 or min-memory=1024"))?;
        let n: u32 = v
            .parse()
            .map_err(|_| format!("VM {k}: '{v}' is not a whole number"))?;
        match k {
            "min-vcpu" if (1..=8).contains(&n) => vm.min_vcpu = Some(n),
            "min-vcpu" => return Err("VM min-vcpu is 1 to 8".into()),
            "min-memory" if (128..=16384).contains(&n) => vm.min_memory_mib = Some(n),
            "min-memory" => return Err("VM min-memory is 128 to 16384 (MiB)".into()),
            other => return Err(format!("VM '{other}' is not min-vcpu or min-memory")),
        }
    }
    if !any {
        return Err("VM needs min-vcpu=N or min-memory=N".into());
    }
    Ok(vm)
}

/// A few well-known credential shapes. Marketplace CI runs gitleaks too; this keeps an
/// obvious one out of a recipe before it is ever pushed.
pub fn looks_like_secret(v: &str) -> bool {
    let b = v.as_bytes();
    let is_akia = b.len() == 20
        && v.starts_with("AKIA")
        && v.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    let is_gh = ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"]
        .iter()
        .any(|p| v.starts_with(p))
        && v.len() >= 30;
    let is_sk = (v.starts_with("sk-") || v.starts_with("sk_live_") || v.starts_with("vam_sk_"))
        && v.len() >= 20;
    let is_slack = v.starts_with("xox")
        && b.get(3).is_some_and(|c| b"baprs".contains(c))
        && b.get(4) == Some(&b'-');
    is_akia || is_gh || is_sk || is_slack || (v.contains("-----BEGIN") && v.contains("PRIVATE KEY"))
}

/// The distinct managers a recipe installs from, for the lock and the builder's egress list.
pub fn managers(recipe: &Recipe) -> BTreeSet<Manager> {
    recipe.packages.iter().map(|p| p.manager).collect()
}

#[cfg(test)]
mod tests;
