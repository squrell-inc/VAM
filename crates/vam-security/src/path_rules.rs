//! What a rule set says of the paths below a folder (BA-R150, BA-R151), and which rules are written
//! with short paths.
//!
//! The node asks about a file tool with the full address. A rule that names only short paths is
//! read on the short form of it, as when the call sent such a path. One that names both forms is
//! read on both: a `forbid` on either refuses, a `permit` has to hold on each (BA-R102).
//!
//! A search of a folder reads files that the node never sees, so it is judged on the rules' text:
//! each condition is read as "can it be true, can it be false, for some path below the folder".
//! Whatever can't be read this way can be both, so such a `forbid` covers the folder and such a
//! `permit` does not.

use cedar_policy::{Effect, EntityUid, Policy, PolicySet};
use serde_json::Value;
use std::str::FromStr;

/// The tool that reads one file. A rule that keeps it from a path keeps the path from being read.
const READ_TOOL: &str = "read_file";

/// The tools whose `path` is a path of files. Another tool's `path` may be anything.
pub(crate) const FILE_TOOLS: [&str; 8] = [
    "read_file",
    "glob",
    "grep",
    "view_page",
    "try_app",
    "write_file",
    "edit_file",
    "delete_file",
];
/// What a read is known to carry in `context.side_effect`: the class of a tool that only reads,
/// as `read_file`, `glob` and `grep` are.
const READ_ONLY: i64 = 1;

/// A search of a folder, as the node asks about it.
#[derive(Debug, Clone, Copy)]
pub struct FolderSearch<'a> {
    /// `Agent::"<urn>"`, as in the requests of the run.
    pub principal: &'a str,
    /// The searching tool.
    pub tool: &'a str,
    /// The folder's full address, without a trailing slash.
    pub folder: &'a str,
    /// The folder as a path inside the workspace, empty for the workspace itself. `None` outside
    /// the workspace, where there is no short form.
    pub short_folder: Option<&'a str>,
    /// Whether a part that no `permit` reaches is closed. It is not for an app call of an agent
    /// with an old policy, which may read there although the policy says nothing.
    pub permits_count: bool,
}

/// Whether a rule may be true, and whether it may be false, over the paths asked about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Truth {
    yes: bool,
    no: bool,
}

const TRUE: Truth = Truth {
    yes: true,
    no: false,
};
const FALSE: Truth = Truth {
    yes: false,
    no: true,
};
const UNKNOWN: Truth = Truth {
    yes: true,
    no: true,
};

impl Truth {
    fn of(value: bool) -> Truth {
        if value {
            TRUE
        } else {
            FALSE
        }
    }
    fn not(self) -> Truth {
        Truth {
            yes: self.no,
            no: self.yes,
        }
    }
    fn and(self, other: Truth) -> Truth {
        Truth {
            yes: self.yes && other.yes,
            no: self.no || other.no,
        }
    }
    fn or(self, other: Truth) -> Truth {
        self.not().and(other.not()).not()
    }
}

/// The requests asked about: one action on every path that starts with `prefix` and goes on.
struct Asked<'a> {
    principal: EntityUid,
    /// The App that the principal is in, for a shared App's limit.
    app: Option<&'a str>,
    action: &'static str,
    /// The tool of an `ExecuteTool` request. `None`: the resource is the path itself.
    tool: Option<&'a str>,
    prefix: String,
}

/// A side of a comparison.
enum Term {
    /// `context.path`, or the resource where it is the path.
    Path,
    Entity(String, String),
    Text(String),
    Number(i64),
    Unknown,
}

impl Asked<'_> {
    fn principal_is(&self, type_name: &str, id: &str) -> bool {
        self.principal.type_name().to_string() == type_name && self.principal.id().unescaped() == id
    }

    /// `left in <type>::"<id>"`, with no hierarchy but a shared App over its agent.
    fn is_in(&self, left: &str, type_name: &str, id: &str) -> Truth {
        match left {
            "principal" => Truth::of(
                self.principal_is(type_name, id) || (type_name == "App" && self.app == Some(id)),
            ),
            _ => match var_term(self, left) {
                Some(term) => self.equals(&term, &Term::Entity(type_name.into(), id.into())),
                None => UNKNOWN,
            },
        }
    }

    fn is_type(&self, left: &str, type_name: &str) -> Truth {
        match left {
            "principal" => Truth::of(self.principal.type_name().to_string() == type_name),
            "action" => Truth::of(type_name == "Action"),
            "resource" if self.tool.is_some() => Truth::of(type_name == "Tool"),
            "resource" => Truth::of(type_name == "Path"),
            _ => UNKNOWN,
        }
    }

    fn equals(&self, left: &Term, right: &Term) -> Truth {
        let below = |path: &str| {
            let may = path.len() > self.prefix.len() && path.starts_with(&self.prefix);
            Truth { yes: may, no: true }
        };
        match (left, right) {
            (Term::Path, Term::Text(path)) | (Term::Text(path), Term::Path) => below(path),
            (Term::Path, Term::Entity(type_name, id))
            | (Term::Entity(type_name, id), Term::Path) => {
                if type_name == "Path" {
                    below(id)
                } else {
                    FALSE
                }
            }
            (Term::Entity(a, b), Term::Entity(c, d)) => Truth::of(a == c && b == d),
            (Term::Text(a), Term::Text(b)) => Truth::of(a == b),
            (Term::Number(a), Term::Number(b)) => Truth::of(a == b),
            _ => UNKNOWN,
        }
    }

    /// Any of `items`, each compared by `one`.
    fn any<'v>(
        &self,
        items: impl IntoIterator<Item = &'v Value>,
        one: impl Fn(&'v Value) -> Truth,
    ) -> Truth {
        items
            .into_iter()
            .fold(FALSE, |so_far, item| so_far.or(one(item)))
    }

    fn eval(&self, expr: &Value) -> Truth {
        let Some((op, body)) = only_entry(expr) else {
            return UNKNOWN;
        };
        let side = |name: &str| &body[name];
        match op {
            "Value" => body.as_bool().map_or(UNKNOWN, Truth::of),
            "!" => self.eval(side("arg")).not(),
            "&&" => self.eval(side("left")).and(self.eval(side("right"))),
            "||" => self.eval(side("left")).or(self.eval(side("right"))),
            "if-then-else" => {
                let test = self.eval(side("if"));
                let (then, other) = (self.eval(side("then")), self.eval(side("else")));
                Truth {
                    yes: (test.yes && then.yes) || (test.no && other.yes),
                    no: (test.yes && then.no) || (test.no && other.no),
                }
            }
            "has" => match (var(side("left")), side("attr").as_str()) {
                (Some("context"), Some("path")) => TRUE,
                (Some("context"), Some("side_effect")) if self.tool.is_some() => TRUE,
                // A read carries the path alone.
                (Some("context"), Some(_)) if self.tool.is_none() => FALSE,
                _ => UNKNOWN,
            },
            "like" => match (term(self, side("left")), pattern(side("pattern"))) {
                (Term::Path, Some(pattern)) => like_below(&self.prefix, &pattern),
                _ => UNKNOWN,
            },
            "==" => self.equals(&term(self, side("left")), &term(self, side("right"))),
            "!=" => self
                .equals(&term(self, side("left")), &term(self, side("right")))
                .not(),
            "<" | "<=" | ">" | ">=" => {
                match (term(self, side("left")), term(self, side("right"))) {
                    (Term::Number(a), Term::Number(b)) => Truth::of(match op {
                        "<" => a < b,
                        "<=" => a <= b,
                        ">" => a > b,
                        _ => a >= b,
                    }),
                    _ => UNKNOWN,
                }
            }
            "is" => match (var(side("left")), side("entity_type").as_str()) {
                (Some(left), Some(type_name)) if body.get("in").is_none() => {
                    self.is_type(left, type_name)
                }
                _ => UNKNOWN,
            },
            "in" => {
                let Some(left) = var(side("left")) else {
                    return UNKNOWN;
                };
                let one = |item: &Value| match term(self, item) {
                    Term::Entity(type_name, id) => self.is_in(left, &type_name, &id),
                    _ => UNKNOWN,
                };
                match members(side("right")) {
                    Some(items) => self.any(items, one),
                    None => one(side("right")),
                }
            }
            "contains" => {
                let right = term(self, side("right"));
                match members(side("left")) {
                    Some(items) => self.any(items, |item| self.equals(&right, &term(self, item))),
                    None => UNKNOWN,
                }
            }
            _ => UNKNOWN,
        }
    }

    /// The scope part `principal`, `action` or `resource` of a policy.
    fn scope(&self, var_name: &str, constraint: &Value) -> Truth {
        let uid = |v: &Value| {
            Some((
                v["type"].as_str()?.to_string(),
                v["id"].as_str()?.to_string(),
            ))
        };
        let entity = uid(&constraint["entity"]);
        match (constraint["op"].as_str(), entity) {
            (Some("All"), _) => TRUE,
            (Some("=="), Some((type_name, id))) => match var_name {
                "principal" => Truth::of(self.principal_is(&type_name, &id)),
                _ => self.is_in(var_name, &type_name, &id),
            },
            (Some("in"), Some((type_name, id))) => self.is_in(var_name, &type_name, &id),
            (Some("in"), None) => match constraint["entities"].as_array() {
                Some(items) => self.any(items, |item| match uid(item) {
                    Some((type_name, id)) => self.is_in(var_name, &type_name, &id),
                    None => UNKNOWN,
                }),
                None => UNKNOWN,
            },
            (Some("is"), _) if constraint.get("in").is_none() => {
                match constraint["entity_type"].as_str() {
                    Some(type_name) => self.is_type(var_name, type_name),
                    None => UNKNOWN,
                }
            }
            _ => UNKNOWN,
        }
    }

    /// Whether the policy, as its JSON, applies.
    fn applies(&self, policy: &Value) -> Truth {
        let scope = ["principal", "action", "resource"]
            .iter()
            .fold(TRUE, |all, part| all.and(self.scope(part, &policy[*part])));
        conditions(policy).fold(scope, |all, (kind, body)| {
            let test = self.eval(body);
            all.and(match kind {
                "when" => test,
                "unless" => test.not(),
                _ => UNKNOWN,
            })
        })
    }
}

fn conditions(policy: &Value) -> impl Iterator<Item = (&str, &Value)> {
    policy["conditions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| (c["kind"].as_str().unwrap_or_default(), &c["body"]))
}

fn only_entry(expr: &Value) -> Option<(&str, &Value)> {
    let map = expr.as_object().filter(|map| map.len() == 1)?;
    map.iter().next().map(|(k, v)| (k.as_str(), v))
}

fn var(expr: &Value) -> Option<&str> {
    expr.get("Var")?.as_str()
}

fn is_context(expr: &Value, attr: &str) -> bool {
    expr.get(".")
        .is_some_and(|get| var(&get["left"]) == Some("context") && get["attr"] == attr)
}

fn is_context_path(expr: &Value) -> bool {
    is_context(expr, "path")
}

fn var_term(asked: &Asked, name: &str) -> Option<Term> {
    match name {
        "principal" => Some(Term::Entity(
            asked.principal.type_name().to_string(),
            asked.principal.id().unescaped().to_string(),
        )),
        "action" => Some(Term::Entity("Action".into(), asked.action.into())),
        "resource" => Some(match asked.tool {
            Some(tool) => Term::Entity("Tool".into(), tool.into()),
            None => Term::Path,
        }),
        _ => None,
    }
}

/// A literal entity, as the JSON of an expression has it.
fn entity_literal(expr: &Value) -> Option<(&str, &str)> {
    let uid = expr.get("Value")?.get("__entity")?;
    Some((uid["type"].as_str()?, uid["id"].as_str()?))
}

fn term(asked: &Asked, expr: &Value) -> Term {
    if is_context_path(expr) {
        return Term::Path;
    }
    if asked.tool.is_some() && is_context(expr, "side_effect") {
        return Term::Number(READ_ONLY);
    }
    if let Some(number) = expr.get("Value").and_then(Value::as_i64) {
        return Term::Number(number);
    }
    if let Some(found) = var(expr).and_then(|name| var_term(asked, name)) {
        return found;
    }
    if let Some((type_name, id)) = entity_literal(expr) {
        return Term::Entity(type_name.into(), id.into());
    }
    match expr.get("Value").and_then(Value::as_str) {
        Some(text) => Term::Text(text.into()),
        None => Term::Unknown,
    }
}

/// The elements of a set literal.
fn members(expr: &Value) -> Option<&Vec<Value>> {
    expr.get("Set")?.as_array()
}

/// A `like` pattern: `None` is a wildcard.
fn pattern(json: &Value) -> Option<Vec<Option<char>>> {
    let mut out = Vec::new();
    for element in json.as_array()? {
        match element.get("Literal").and_then(Value::as_str) {
            Some(text) => out.extend(text.chars().map(Some)),
            None if element == "Wildcard" => out.push(None),
            None => return None,
        }
    }
    Some(out)
}

/// `like` over every string that starts with `prefix` and goes on.
fn like_below(prefix: &str, pattern: &[Option<char>]) -> Truth {
    let end = pattern.len();
    // The positions of the pattern that reading `prefix` can stop at.
    let close = |at: &mut Vec<bool>| {
        for i in 0..end {
            if at[i] && pattern[i].is_none() {
                at[i + 1] = true;
            }
        }
    };
    let mut at = vec![false; end + 1];
    at[0] = true;
    close(&mut at);
    for c in prefix.chars() {
        let mut next = vec![false; end + 1];
        for i in (0..end).filter(|&i| at[i]) {
            match pattern[i] {
                None => next[i] = true,
                Some(literal) if literal == c => next[i + 1] = true,
                Some(_) => {}
            }
        }
        close(&mut next);
        at = next;
    }
    // What is left of the pattern can take more: there is something to take. Only wildcards are
    // left: it takes whatever follows.
    Truth {
        yes: (0..end).any(|i| at[i]),
        no: !(0..end).any(|i| at[i] && pattern[i..].iter().all(Option::is_none)),
    }
}

/// Whether any node of `expr` passes `test`.
fn any_node(expr: &Value, test: &dyn Fn(&Value) -> bool) -> bool {
    test(expr)
        || match expr {
            Value::Array(items) => items.iter().any(|item| any_node(item, test)),
            Value::Object(map) => map.values().any(|item| any_node(item, test)),
            _ => false,
        }
}

fn reads_the_path(policy: &Value) -> bool {
    conditions(policy).any(|(_, body)| any_node(body, &is_context_path))
}

/// A literal that a rule compares a path with, `None` a wildcard of a `like` pattern.
type Literal = Vec<Option<char>>;

fn whole(text: &str) -> Literal {
    text.chars().map(Some).collect()
}

fn text_of(literal: &[Option<char>]) -> String {
    literal.iter().flatten().collect()
}

/// Every string literal and `Path` id in `expr`.
fn each_text(expr: &mut Value, visit: &mut dyn FnMut(&mut Literal)) {
    match expr {
        Value::Array(items) => items.iter_mut().for_each(|item| each_text(item, visit)),
        Value::Object(map) => {
            if map.get("type").is_some_and(|t| t == "Path") {
                if let Some(Value::String(id)) = map.get_mut("id") {
                    let mut literal = whole(id);
                    visit(&mut literal);
                    *id = text_of(&literal);
                }
                return;
            }
            for (key, item) in map.iter_mut() {
                match item {
                    Value::String(text) if key == "Value" => {
                        let mut literal = whole(text);
                        visit(&mut literal);
                        *text = text_of(&literal);
                    }
                    _ => each_text(item, visit),
                }
            }
        }
        _ => {}
    }
}

/// Every literal that the policy, as its JSON, compares a path or the resource with.
fn each_path_literal(policy: &mut Value, visit: &mut dyn FnMut(&mut Literal)) {
    fn walk(expr: &mut Value, visit: &mut dyn FnMut(&mut Literal)) {
        let of_path = |expr: &Value| {
            any_node(expr, &|node| {
                is_context_path(node) || var(node) == Some("resource")
            })
        };
        match expr {
            Value::Array(items) => items.iter_mut().for_each(|item| walk(item, visit)),
            Value::Object(map) => {
                for (op, sides) in map.iter_mut() {
                    let left = of_path(&sides["left"]);
                    let right = of_path(&sides["right"]);
                    match op.as_str() {
                        "like" if left => {
                            if let Some(mut literal) = pattern(&sides["pattern"]) {
                                let written = literal.clone();
                                visit(&mut literal);
                                if literal != written {
                                    sides["pattern"] = literal
                                        .iter()
                                        .map(|c| match c {
                                            Some(c) => {
                                                serde_json::json!({ "Literal": c.to_string() })
                                            }
                                            None => Value::from("Wildcard"),
                                        })
                                        .collect();
                                }
                            }
                        }
                        "==" | "!=" | "in" | "contains" => {
                            if left {
                                each_text(&mut sides["right"], visit);
                            }
                            if right {
                                each_text(&mut sides["left"], visit);
                            }
                        }
                        _ => {}
                    }
                    walk(sides, visit);
                }
            }
            _ => {}
        }
    }
    for part in ["entity", "entities"] {
        if let Some(uids) = policy["resource"].get_mut(part) {
            each_text(uids, visit);
        }
    }
    let conditions = policy.get_mut("conditions").and_then(Value::as_array_mut);
    for condition in conditions.into_iter().flatten() {
        walk(&mut condition["body"], visit);
    }
}

/// Which form of a workspace path a rule is read on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    Long,
    Short,
    Both,
}

/// A short path starts with neither `/` nor `*`. A full one starts with `/`. A `forbid` also
/// counts a pattern such as `*/private/*`, which the full address can match where the short form
/// does not; reading it on both only refuses more.
fn form_of(effect: Effect, policy: &Value) -> Form {
    let (mut short, mut full) = (false, false);
    each_path_literal(&mut policy.clone(), &mut |literal| match literal.first() {
        Some(Some('/')) => full = true,
        Some(Some(_)) => short = true,
        Some(None) => full |= effect == Effect::Forbid && literal.contains(&Some('/')),
        None => {}
    });
    match (short, full) {
        (false, _) => Form::Long,
        (true, false) => Form::Short,
        (true, true) => Form::Both,
    }
}

/// The policy with the `./` in front of its paths dropped, as it is from a call's.
fn without_dots(policy: &Value) -> Value {
    let mut policy = policy.clone();
    each_path_literal(&mut policy, &mut |literal| {
        let mut rest = literal.as_slice();
        while let [Some('.'), Some('/'), after @ ..] = rest {
            rest = after;
            while let [Some('/'), after @ ..] = rest {
                rest = after;
            }
        }
        if rest.len() < literal.len() {
            *literal = match rest {
                [] => whole("."),
                rest => rest.to_vec(),
            };
        }
    });
    policy
}

/// The policy as it is asked about a short path. One that can't be rewritten stays as written.
fn on_short_paths(policy: &Policy) -> Policy {
    policy
        .to_json()
        .ok()
        .and_then(|json| Policy::from_json(Some(policy.id().clone()), without_dots(&json)).ok())
        .unwrap_or_else(|| policy.clone())
}

/// The form of a policy. One that can't be read is taken to name both.
fn form_of_policy(policy: &Policy) -> Form {
    policy
        .to_json()
        .map_or(Form::Both, |json| form_of(policy.effect(), &json))
}

/// The `forbid` rules of `set` that compare a path with a short one, as asked about a short path.
pub(crate) fn short_path_forbids(set: &PolicySet) -> PolicySet {
    let chosen = set
        .policies()
        .filter(|p| p.effect() == Effect::Forbid && form_of_policy(p) != Form::Long)
        .map(on_short_paths);
    // Ids that were unique in one set are unique in a part of it.
    PolicySet::from_policies(chosen).unwrap_or_else(|_| set.clone())
}

/// A rule set as the check on a file tool asks it: each rule on the form that it names.
#[derive(Clone)]
pub(crate) struct ByForm {
    /// Asked about the full address: the rules with no short path, and the `forbid` rules with
    /// both.
    pub(crate) long: PolicySet,
    /// Asked about the short form: the rules with short paths alone, and the `forbid` rules with
    /// both.
    pub(crate) short: PolicySet,
    /// The `permit` rules with both, to be asked about each form; one has to hold on each.
    pub(crate) both_long: PolicySet,
    pub(crate) both_short: PolicySet,
}

/// `None` where no rule names a short path: the set is then asked as it is.
pub(crate) fn by_form(set: &PolicySet) -> Option<ByForm> {
    let rules: Vec<(&Policy, Form)> = set.policies().map(|p| (p, form_of_policy(p))).collect();
    if rules.iter().all(|(_, form)| *form == Form::Long) {
        return None;
    }
    let part = |keep: &dyn Fn(Effect, Form) -> bool, short: bool| {
        let chosen = rules
            .iter()
            .filter(|(p, form)| keep(p.effect(), *form))
            .map(|(p, _)| {
                if short {
                    on_short_paths(p)
                } else {
                    (*p).clone()
                }
            });
        PolicySet::from_policies(chosen).ok()
    };
    let both = |effect, form| effect == Effect::Permit && form == Form::Both;
    let long = |effect, form| match form {
        Form::Long => true,
        Form::Short => false,
        Form::Both => effect == Effect::Forbid,
    };
    let short = |effect, form| match form {
        Form::Long => false,
        Form::Short => true,
        Form::Both => effect == Effect::Forbid,
    };
    Some(ByForm {
        long: part(&long, false)?,
        short: part(&short, true)?,
        both_long: part(&both, false)?,
        both_short: part(&both, true)?,
    })
}

/// Whether the rules of `set` keep something below the folder from being read.
pub(crate) fn reaches_closed<'a>(
    set: &PolicySet,
    search: &FolderSearch<'a>,
    app: Option<&'a str>,
) -> bool {
    let Ok(principal) = EntityUid::from_str(search.principal) else {
        return true;
    };
    let asked = |action: &'static str, tool: Option<&'a str>, prefix: String| Asked {
        principal: principal.clone(),
        app,
        action,
        tool,
        prefix,
    };
    let requests = |prefix: &str| {
        [
            asked("ReadFile", None, prefix.to_string()),
            asked("ExecuteTool", Some(READ_TOOL), prefix.to_string()),
            asked("ExecuteTool", Some(search.tool), prefix.to_string()),
        ]
    };
    let long = requests(&format!("{}/", search.folder));
    let short = search.short_folder.map(|folder| match folder {
        "" => requests(""),
        folder => requests(&format!("{folder}/")),
    });

    // What a rule says of the calls of `tool` in the folder, on the forms that it is read on.
    let on_tool = |effect: Effect, json: &Value, tool: usize| {
        let full = long[tool].applies(json);
        let Some(short) = &short else {
            return full;
        };
        match form_of(effect, json) {
            Form::Long => full,
            Form::Short => short[tool].applies(&without_dots(json)),
            Form::Both if effect == Effect::Forbid => {
                full.or(short[tool].applies(&without_dots(json)))
            }
            Form::Both => full.and(short[tool].applies(&without_dots(json))),
        }
    };
    // The requests after the first are calls of a tool: reading one file, and the search.
    let tools = 1..long.len();
    let forbidden = |policy: &Policy| {
        let Ok(json) = policy.to_json() else {
            return true;
        };
        // The check on the file is asked about the long address, and about the short one for a
        // rule that has one.
        long[0].applies(&json).yes
            || short.as_ref().is_some_and(|short| {
                form_of(Effect::Forbid, &json) != Form::Long
                    && short[0].applies(&without_dots(&json)).yes
            })
            // A tool rule that reads no path is about the tool, not about what may be read.
            || (reads_the_path(&json)
                && tools.clone().any(|tool| on_tool(Effect::Forbid, &json, tool).yes))
    };
    let permitted = |policy: &Policy| {
        policy
            .to_json()
            .is_ok_and(|json| !long[0].applies(&json).no)
    };
    let of = |effect: Effect| set.policies().filter(move |p| p.effect() == effect);
    // Where a `permit` on a tool names paths, one `permit` has to reach the whole folder. With
    // none that names a path, the tool's permits say nothing of what may be read.
    let narrowed = |tool: usize| {
        let permits: Vec<(Truth, bool)> = of(Effect::Permit)
            .filter_map(|p| p.to_json().ok())
            .map(|json| {
                let paths = reads_the_path(&json);
                (on_tool(Effect::Permit, &json, tool), paths)
            })
            .collect();
        permits.iter().any(|(truth, paths)| *paths && truth.yes)
            && !permits
                .iter()
                .any(|(truth, paths)| if *paths { !truth.no } else { truth.yes })
    };
    of(Effect::Forbid).any(forbidden)
        || (search.permits_count
            && (!of(Effect::Permit).any(permitted) || tools.clone().any(narrowed)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WS: &str = "/mnt/drive9/workspace";

    fn closed(cedar: &str, folder: &str) -> bool {
        let full = match folder {
            "" => WS.to_string(),
            folder => format!("{WS}/{folder}"),
        };
        reaches_closed(
            &PolicySet::from_str(cedar).expect("parses"),
            &FolderSearch {
                principal: "Agent::\"a\"",
                tool: "grep",
                folder: &full,
                short_folder: Some(folder),
                permits_count: true,
            },
            None,
        )
    }

    fn rule(test: &str) -> String {
        format!("permit (principal, action, resource); forbid (principal, action == Action::\"ReadFile\", resource) when {{ {test} }};")
    }

    #[test]
    fn ba_r150_a_pattern_is_followed_into_the_folder() {
        let like = |pattern: &str, folder: &str| {
            closed(
                &rule(&format!(
                    "context has path && context.path like \"{pattern}\""
                )),
                folder,
            )
        };
        for (pattern, folder) in [
            ("/mnt/drive9/workspace/a/b/*", "a"),
            ("/mnt/drive9/workspace/a/*", "a/c/d"),
            ("/mnt/drive9/workspace/a/*/k", "a/c"),
            ("/mnt/*/k", ""),
            ("*k", "a"),
            ("*", "a"),
        ] {
            assert!(like(pattern, folder), "{pattern} {folder}");
        }
        for (pattern, folder) in [
            ("/mnt/drive9/workspace/a/*", "b"),
            ("/mnt/drive9/workspace/a/*", "ab"),
            ("/mnt/drive9/workspace/a", "a"),
            ("/mnt/drive9/workspace/a/", "a"),
            ("/mnt/drive9/skills/*", ""),
        ] {
            assert!(!like(pattern, folder), "{pattern} {folder}");
        }
    }

    #[test]
    fn ba_r150_the_conditions_around_a_pattern_are_read() {
        let secret = "context.path like \"/mnt/drive9/workspace/secret/*\"";
        // A negation closes what its pattern does not cover, and nothing where it covers all.
        assert!(closed(
            &rule(&format!("context has path && !({secret})")),
            "notes"
        ));
        assert!(!closed(
            &rule(&format!("context has path && !({secret})")),
            "secret"
        ));
        // A rule that needs what a read never carries forbids no read.
        assert!(!closed(
            "permit (principal, action, resource); forbid (principal, action, resource) \
             when { context has side_effect && context.side_effect > 1 };",
            "",
        ));
        assert!(!closed(
            &rule(&format!("principal == Agent::\"other\" && {secret}")),
            ""
        ));
        assert!(closed(
            &rule(&format!("principal == Agent::\"a\" && {secret}")),
            ""
        ));
    }

    #[test]
    fn ba_r150_one_permit_has_to_reach_the_whole_folder() {
        let permit = |test: &str| {
            format!(
                "permit (principal, action == Action::\"ReadFile\", resource) \
                 when {{ context has path && {test} }};"
            )
        };
        let all = "context.path like \"/mnt/drive9/workspace/*\"";
        let less = "!(context.path like \"/mnt/drive9/workspace/secret/*\")";
        assert!(!closed(&permit(all), ""));
        assert!(closed(&permit(&format!("{all} && {less}")), ""));
        assert!(!closed(&permit(&format!("{all} && {less}")), "notes"));
    }

    const READS: &str = "permit (principal, action == Action::\"ReadFile\", resource);";

    fn tools(effect: &str, clauses: &str) -> String {
        format!("{effect} (principal, action == Action::\"ExecuteTool\", resource) {clauses};")
    }

    #[test]
    fn ba_r150_a_short_rule_is_followed_on_the_short_form() {
        let outside = format!(
            "permit (principal, action, resource); {}",
            tools(
                "forbid",
                "when { context has path } unless { context.path like \"apps/*\" }"
            )
        );
        assert!(!closed(&outside, "apps"));
        assert!(closed(&outside, "notes"));
        assert!(closed(&outside, ""));
        let dot = format!(
            "permit (principal, action, resource); {}",
            tools(
                "forbid",
                "when { context has path && context.path like \"./secret/*\" }"
            )
        );
        assert!(closed(&dot, ""));
        assert!(closed(&dot, "secret"));
        assert!(!closed(&dot, "notes"));
    }

    #[test]
    fn ba_r150_a_number_that_a_read_is_known_to_have() {
        let forbid = |test: &str| {
            format!(
                "permit (principal, action, resource); forbid (principal, action, resource) \
                 when {{ context has path && context has side_effect && {test} && \
                 context.path like \"/mnt/drive9/workspace/a/*\" }};"
            )
        };
        for test in [
            "context.side_effect >= 3",
            "context.side_effect > 1",
            "context.side_effect < 1",
            "context.side_effect <= 0",
            "context.side_effect == 2",
            "context.side_effect != 1",
            "[2, 3].contains(context.side_effect)",
        ] {
            // The check on the file carries no number, so only the one on the tool is at stake.
            assert!(!closed(&forbid(test), ""), "{test}");
        }
        for test in [
            "context.side_effect >= 1",
            "context.side_effect > 0",
            "context.side_effect < 2",
            "context.side_effect <= 1",
            "context.side_effect == 1",
            "3 > context.side_effect",
        ] {
            let tool_only = tools(
                "forbid",
                &format!(
                    "when {{ context has path && context has side_effect && {test} && \
                     context.path like \"/mnt/drive9/workspace/a/*\" }}"
                ),
            );
            let rules = format!("permit (principal, action, resource); {tool_only}");
            assert!(closed(&rules, ""), "{test}");
        }
    }

    #[test]
    fn ba_r150_a_narrowed_permit_on_a_tool() {
        let all = "context.path like \"/mnt/drive9/workspace/*\"";
        let less = "!(context.path like \"/mnt/drive9/workspace/secret/*\")";
        let narrowed = tools(
            "permit",
            &format!("when {{ context has path && {all} && {less} }}"),
        );
        assert!(closed(&format!("{READS} {narrowed}"), ""));
        assert!(!closed(&format!("{READS} {narrowed}"), "notes"));
        // A short one too.
        let short = tools(
            "permit",
            "when { context has path } unless { context.path like \"secret/*\" }",
        );
        assert!(closed(&format!("{READS} {short}"), ""));
        assert!(!closed(&format!("{READS} {short}"), "notes"));
        // Another permit that reaches the whole folder opens it.
        let whole = tools("permit", &format!("when {{ context has path && {all} }}"));
        assert!(!closed(&format!("{READS} {narrowed} {whole}"), ""));
        // For one of the two tools only: the other is still narrowed.
        for (tool, other) in [("grep", "read_file"), ("read_file", "grep")] {
            let free = format!(
                "permit (principal, action == Action::\"ExecuteTool\", resource == Tool::\"{tool}\");"
            );
            let cut = format!(
                "permit (principal, action == Action::\"ExecuteTool\", resource == Tool::\"{other}\") \
                 when {{ context has path && {all} && {less} }};"
            );
            assert!(closed(&format!("{READS} {free} {cut}"), ""), "{other}");
            // With `grep` alone there is no permit for `read_file`, and that closes nothing.
            assert!(!closed(&format!("{READS} {free}"), ""), "{tool}");
        }
    }
}
