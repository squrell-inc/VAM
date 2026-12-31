//! The walk through the screens of an app (full-apps FA-R392, FA-R393, FA-R395): from the first
//! screen it follows the moves of the drawn screens, menu entries first, and checks and draws
//! each screen it opens, on the test's copy.

use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use vam_doc::app_page::Move;
use vam_spec::app_files::App;
use vam_spec::app_manifest::AppManifest;
use vam_spec::app_place::{self, At};

use super::report::Report;
use super::small::{Opened, Test};
use super::{PageCheck, Shown};

/// Most screens opened by both walks together.
const MAX_OPENINGS: usize = 80;

/// What an opened screen did.
#[derive(Debug, Clone)]
enum Seen {
    Ok,
    Failed(String),
}

/// Both walks of a test.
pub(super) struct Walk<'a> {
    app: &'a App,
    manifest: &'a AppManifest,
    seen: BTreeMap<String, Seen>,
    /// Why the screens that were not opened are not, when it is the same for all of them.
    all: Option<&'static str>,
    links: BTreeMap<String, BTreeSet<String>>,
    /// The drawn screens that had a list without rows.
    bare: BTreeSet<String>,
    /// The screens that a search form leads to, and the drawn screens that showed it.
    searches: BTreeMap<String, BTreeSet<String>>,
    openings: usize,
    left: Duration,
    cut: bool,
}

/// The screens to open in one walk: the menu's first.
#[derive(Default)]
struct Queue {
    menu: VecDeque<At>,
    rest: VecDeque<At>,
    /// The screen and the kind of each move already queued.
    kinds: HashSet<(String, String, Vec<String>)>,
}

impl<'a> Walk<'a> {
    pub(super) fn new(app: &'a App, manifest: &'a AppManifest, limit: Duration) -> Self {
        Self {
            app,
            manifest,
            seen: BTreeMap::new(),
            all: None,
            links: BTreeMap::new(),
            bare: BTreeSet::new(),
            searches: BTreeMap::new(),
            openings: 0,
            left: limit,
            cut: false,
        }
    }

    /// Takes the moves of one drawn screen.
    fn moves(&mut self, from: &str, moves: Vec<Move>, queue: &mut Queue) {
        for found in moves {
            if found.fields {
                let shown_by = self.searches.entry(found.screen).or_default();
                shown_by.insert(from.to_string());
                continue;
            }
            let names = found.values.keys().cloned().collect();
            let kind = (from.to_string(), found.screen.clone(), names);
            if queue.kinds.contains(&kind) {
                continue;
            }
            let values: Map<String, Value> = found
                .values
                .into_iter()
                .map(|(name, value)| (name, Value::String(value)))
                .collect();
            let sent = json!({"screen": found.screen, "values": values});
            // A value that doesn't fit is a row without it: the next one may have it.
            let Ok(at) = app_place::check(&self.manifest.value, &sent) else {
                continue;
            };
            queue.kinds.insert(kind);
            match found.menu {
                true => queue.menu.push_back(at),
                false => queue.rest.push_back(at),
            }
        }
    }

    /// One walk, from the first screen as `page` and `shown` say that it was drawn.
    pub(super) async fn pass(&mut self, test: &Test<'_>, page: &PageCheck, shown: Option<Shown>) {
        let Some(first) = app_place::first(&self.manifest.value) else {
            return;
        };
        let shown = match (page, shown) {
            (PageCheck::Opens | PageCheck::Warned(_), Some(shown)) => shown,
            (PageCheck::Fault(text), _) => return self.faulty(text),
            _ => return,
        };
        self.links = shown.links;
        self.good(&first.screen);
        let mut queue = Queue::default();
        let mut opened = HashSet::from([place(&first)]);
        let mut good = BTreeSet::from([first.screen.clone()]);
        self.moves(&first.screen, shown.moves, &mut queue);
        let started = Instant::now();
        let by = started + self.left;
        while self
            .app
            .screens
            .iter()
            .any(|s| !good.contains(&s.name) && !self.failed(&s.name))
        {
            let Some(at) = queue.menu.pop_front().or_else(|| queue.rest.pop_front()) else {
                break;
            };
            if self.failed(&at.screen) || !opened.insert(place(&at)) {
                continue;
            }
            if self.openings >= MAX_OPENINGS || Instant::now() >= by {
                self.cut = true;
                break;
            }
            self.openings += 1;
            let screen = at.screen.clone();
            let state = match test.open(Some(at.clone()), by).await {
                Opened::Data(state) => state,
                Opened::Gone => continue,
                Opened::OutOfTime => {
                    self.cut = true;
                    break;
                }
                Opened::Failed(why) => {
                    self.seen.insert(screen, Seen::Failed(why));
                    continue;
                }
            };
            let bare = state.as_object().is_some_and(|state| {
                let empty = |v: &Value| v.as_array().is_some_and(Vec::is_empty);
                state.values().any(empty)
            });
            let drawn = test
                .core
                .draw(test.manifest, test.tried, state, Some(at))
                .await;
            match drawn {
                (PageCheck::Opens | PageCheck::Warned(_), Some(shown)) => {
                    self.good(&screen);
                    if bare {
                        self.bare.insert(screen.clone());
                    }
                    good.insert(screen.clone());
                    self.moves(&screen, shown.moves, &mut queue);
                }
                (PageCheck::Fault(text), _) => {
                    self.seen.insert(screen, Seen::Failed(text));
                }
                _ => {
                    self.cut = true;
                    break;
                }
            }
        }
        self.left = self.left.saturating_sub(started.elapsed());
    }

    /// The walk after the presses: a screen may need a first row.
    pub(super) async fn again(&mut self, test: &Test<'_>) {
        let Some(first) = app_place::first(&self.manifest.value) else {
            return;
        };
        if self.all.is_some()
            || self.failed(&first.screen)
            || self.openings >= MAX_OPENINGS
            || self.left.is_zero()
        {
            return;
        }
        let started = Instant::now();
        let opened = test.open(None, started + self.left).await;
        self.openings += 1;
        let state = match opened {
            Opened::Data(state) => state,
            Opened::Failed(why) => {
                self.seen.insert(first.screen, Seen::Failed(why));
                return;
            }
            Opened::Gone | Opened::OutOfTime => return,
        };
        let (page, shown) = test.core.draw(test.manifest, test.tried, state, None).await;
        self.left = self.left.saturating_sub(started.elapsed());
        match page {
            PageCheck::Fault(text) => {
                self.seen.insert(first.screen, Seen::Failed(text));
            }
            page => self.pass(test, &page, shown).await,
        }
    }

    fn good(&mut self, screen: &str) {
        // A failure in either walk stays.
        self.seen.entry(screen.to_string()).or_insert(Seen::Ok);
    }

    fn failed(&self, screen: &str) -> bool {
        matches!(self.seen.get(screen), Some(Seen::Failed(_)))
    }

    /// The first screen has a fault, so no screen can be followed from it.
    fn faulty(&mut self, text: &str) {
        self.all = Some("mend the faults first");
        for screen in &self.app.screens {
            let named = |line: &&str| {
                line.strip_prefix(screen.file.as_str())
                    .is_some_and(|rest| rest.starts_with([',', ':']))
            };
            let lines: Vec<&str> = text.lines().filter(named).collect();
            if !lines.is_empty() {
                self.seen
                    .insert(screen.name.clone(), Seen::Failed(lines.join("\n")));
            }
        }
    }

    /// Why no walk opened `screen`.
    fn not_reached(&self, screen: &str) -> String {
        if let Some(all) = self.all {
            return all.to_string();
        }
        if self.cut {
            return "the walk stopped at its limit of 80 openings or 20 s".to_string();
        }
        let mut from: Vec<&str> = self
            .links
            .get(screen)
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        if let Some(search) = self.searches.get(screen) {
            // A search of the frame is drawn on every screen.
            let mut drawn = self.seen.iter().filter(|(_, s)| matches!(s, Seen::Ok));
            let frame = drawn.all(|(name, _)| search.contains(name));
            from.retain(|s| !search.contains(*s) && !(frame && *s == "app.blocks"));
            if from.is_empty() {
                return "only a search form leads to it".to_string();
            }
        }
        let (last, others) = match from.split_last() {
            Some(split) => split,
            None => return "no menu entry, Go or form leads to it".to_string(),
        };
        if !others.is_empty() {
            let others = others.join(", ");
            return format!(
                "only {others} and {last} link to it, and none shows a move to it with this data"
            );
        }
        let why = match self.seen.get(*last) {
            Some(Seen::Failed(_)) => format!("{last} failed"),
            None if *last != "app.blocks" => format!("{last} was not reached"),
            _ if self.bare.contains(*last) => format!("{last} has no rows in this data"),
            _ => format!("{last} shows no move to it with this data"),
        };
        format!("only {last} links to it, and {why}")
    }

    /// Puts what both walks found into the answer. Nothing without a drawn first screen.
    pub(super) fn tell(&self, report: &mut Report) {
        if self.seen.is_empty() && self.all.is_none() {
            return;
        }
        let said = self.app.screens.iter().map(|screen| {
            let name = &screen.name;
            let said = match self.seen.get(name) {
                Some(Seen::Ok) => "ok".to_string(),
                Some(Seen::Failed(why)) => format!("failed: {why}"),
                None => format!("notReached: {}", self.not_reached(name)),
            };
            (name.clone(), said)
        });
        let searched = self.searches.keys().map(String::as_str);
        report.walked(said.collect(), searched);
    }
}

/// A screen with its values, whatever menu entry led to it.
fn place(at: &At) -> String {
    format!("{} {}", at.screen, Value::Object(at.values.clone()))
}
