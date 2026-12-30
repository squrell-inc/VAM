//! The parser: `name = Expr` statements, `#` comments, values (grammar.md sections 4 and 6).
//! Operators and `? :` parse so the checker can refuse them with a hint; the first error stops.

use super::issue::Code;
use super::lex::{lex, ParseError, Tok, Token};
use super::model::{Call, Define, Expr, ExprKind, MapEntry, Named, PathRoot, Program, Stmt};

/// Names that cannot be statement names.
pub const RESERVED: [&str; 11] = [
    "data", "item", "true", "false", "null", "money", "number", "percent", "date", "datetime",
    "ago",
];

/// How deep brackets and parentheses may nest while parsing (the checker's depth cap is 16
/// components; this only keeps the recursive parser safe on hostile input).
const MAX_PARSE_DEPTH: usize = 96;

/// Most operators of one statement. A chain like `1+1+...` nests one level for each, and what
/// walks, copies or drops the tree goes down level by level.
const MAX_OPERATORS: usize = 96;

/// Most bytes of the program of an app page (grammar.md section 12).
pub const MAX_APP_SOURCE_BYTES: usize = 64 * 1024;

/// `[a-z][a-z0-9_]{0,39}`.
pub fn valid_name(s: &str) -> bool {
    let mut it = s.chars();
    matches!(it.next(), Some(c) if c.is_ascii_lowercase())
        && s.len() <= 40
        && it.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

pub fn parse(src: &str) -> Result<Program, ParseError> {
    Parser::new(lex(src)?).program(None)
}

/// [`parse`] for a file of an app made of files, which may also make own blocks (FA-R310).
pub(crate) fn parse_blocks(src: &str) -> Result<(Program, Vec<Define>), ParseError> {
    let mut defines = Vec::new();
    let program = Parser::new(lex(src)?).program(Some(&mut defines))?;
    Ok((program, defines))
}

/// Parses the text inside `{...}` of an interpolation as one expression.
pub fn parse_inner(src: &str) -> Result<Expr, ParseError> {
    parse_inner_in(src, &[])
}

/// [`parse_inner`] inside the body of an own block, where `p.name` goes on from a parameter.
pub(crate) fn parse_inner_in(src: &str, params: &[String]) -> Result<Expr, ParseError> {
    let mut p = Parser::new(lex(src)?);
    p.params = params.to_vec();
    let e = p.expr()?;
    if !matches!(p.peek().tok, Tok::Nl) {
        let t = p.peek();
        return Err(ParseError::new(
            Code::Syntax,
            t.line,
            t.col,
            "extra text",
            "",
        ));
    }
    Ok(e)
}

struct Parser {
    t: Vec<Token>,
    i: usize,
    depth: usize,
    operators: usize,
    /// The parameters of the own block whose body is being read.
    params: Vec<String>,
}

fn describe(t: &Token) -> String {
    match &t.tok {
        Tok::Nl => "end of line".into(),
        Tok::Eof => "end of file".into(),
        Tok::P(p) => format!("'{p}'"),
        Tok::Id(w) => format!("'{w}'"),
        Tok::Str(s) | Tok::Raw(s) => format!("{s:?}"),
        Tok::Num { value, .. } => format!("{value}"),
    }
}

impl Parser {
    fn new(t: Vec<Token>) -> Self {
        Parser {
            t,
            i: 0,
            depth: 0,
            operators: 0,
            params: Vec::new(),
        }
    }

    /// Whether `Name(...) =` starts here.
    fn defines(&self) -> bool {
        if !matches!(self.peek().tok, Tok::Id(_)) || !self.is_p_at(1, "(") {
            return false;
        }
        let mut open = 0usize;
        for (k, t) in self.t.iter().enumerate().skip(self.i + 1) {
            match t.tok {
                Tok::P("(" | "[" | "{") => open += 1,
                Tok::P(")" | "]" | "}") => open = open.saturating_sub(1),
                Tok::Eof => return false,
                _ => {}
            }
            if open == 0 {
                return matches!(self.t.get(k + 1).map(|t| &t.tok), Some(Tok::P("=")));
            }
        }
        false
    }

    fn define(&mut self) -> Result<Define, ParseError> {
        let tok = self.next();
        let Tok::Id(name) = tok.tok else {
            return Err(ParseError::new(
                Code::Syntax,
                tok.line,
                tok.col,
                "an own block starts with its name",
                "",
            ));
        };
        self.expect_p("(", "")?;
        let mut params = Vec::new();
        while !self.is_p(")") {
            let t = self.next();
            let Tok::Id(param) = t.tok else {
                return Err(ParseError::new(
                    Code::Syntax,
                    t.line,
                    t.col,
                    format!("expected the name of a parameter, found {}", describe(&t)),
                    format!("write {name}(a, b) = ..."),
                ));
            };
            params.push(param);
            if !self.is_p(")") {
                self.expect_p(",", "separate parameters with commas")?;
            }
        }
        self.next();
        self.expect_p("=", "")?;
        self.operators = 0;
        self.params = params;
        let expr = self.expr();
        let params = std::mem::take(&mut self.params);
        let expr = expr?;
        self.line_ends()?;
        Ok(Define {
            name,
            params,
            expr,
            line: tok.line,
            col: tok.col,
        })
    }

    fn line_ends(&mut self) -> Result<(), ParseError> {
        let end = self.next();
        if matches!(end.tok, Tok::Nl) {
            return Ok(());
        }
        Err(ParseError::new(
            Code::Syntax,
            end.line,
            end.col,
            format!(
                "unexpected {} after the end of the statement",
                describe(&end)
            ),
            "one statement per line; check for a missing comma or bracket",
        ))
    }

    fn peek(&self) -> &Token {
        let last = self.t.len() - 1;
        &self.t[self.i.min(last)]
    }
    fn peek_at(&self, k: usize) -> &Token {
        let last = self.t.len() - 1;
        &self.t[(self.i + k).min(last)]
    }
    fn next(&mut self) -> Token {
        let t = self.peek().clone();
        if self.i < self.t.len() - 1 {
            self.i += 1;
        }
        t
    }
    fn is_p(&self, v: &str) -> bool {
        self.is_p_at(0, v)
    }
    fn is_p_at(&self, k: usize, v: &str) -> bool {
        matches!(&self.peek_at(k).tok, Tok::P(p) if *p == v)
    }
    fn expect_p(&mut self, v: &str, fix: &str) -> Result<Token, ParseError> {
        let t = self.next();
        if matches!(&t.tok, Tok::P(p) if *p == v) {
            Ok(t)
        } else {
            Err(ParseError::new(
                Code::Syntax,
                t.line,
                t.col,
                format!("expected '{v}', found {}", describe(&t)),
                fix,
            ))
        }
    }

    /// With `defines`, own blocks may stand between the statements.
    fn program(&mut self, mut defines: Option<&mut Vec<Define>>) -> Result<Program, ParseError> {
        let mut stmts = Vec::new();
        loop {
            while matches!(self.peek().tok, Tok::Nl) {
                self.next();
            }
            if matches!(self.peek().tok, Tok::Eof) {
                break;
            }
            match defines.as_deref_mut() {
                Some(found) if self.defines() => found.push(self.define()?),
                _ => stmts.push(self.statement()?),
            }
        }
        Ok(Program { stmts })
    }

    fn statement(&mut self) -> Result<Stmt, ParseError> {
        let tok = self.next();
        let Tok::Id(name) = &tok.tok else {
            return Err(ParseError::new(
                Code::Syntax,
                tok.line,
                tok.col,
                "a statement starts with a name",
                "write name = Component(...)",
            ));
        };
        let name = name.clone();
        if self.is_p(":") {
            return Err(ParseError::new(
                Code::Syntax,
                tok.line,
                tok.col,
                "statements use '=' not ':'",
                format!("write {name} = ..."),
            ));
        }
        if self.is_p("(") {
            return Err(ParseError::new(
                Code::Syntax,
                tok.line,
                tok.col,
                format!("a statement is name = Component(...); found a loose call to {name}(...)"),
                format!("give it a name: part = {name}(...), then use part in a children list"),
            ));
        }
        if !valid_name(&name) {
            let lower = name.to_lowercase();
            let fix = if lower != name && valid_name(&lower) {
                format!("rename to {lower}")
            } else {
                "use a-z, 0-9 and _, starting with a letter, at most 40 characters".to_string()
            };
            return Err(ParseError::new(
                Code::BadName,
                tok.line,
                tok.col,
                format!(
                    "statement name '{name}' must be lower case letters, digits and _, starting with a letter"
                ),
                fix,
            ));
        }
        if RESERVED.contains(&name.as_str()) {
            return Err(ParseError::new(
                Code::BadName,
                tok.line,
                tok.col,
                format!("'{name}' is a reserved word"),
                "pick another name",
            ));
        }
        self.expect_p("=", &format!("write {name} = Component(...)"))?;
        self.operators = 0;
        let expr = self.expr()?;
        self.line_ends()?;
        Ok(Stmt {
            name,
            expr,
            line: tok.line,
            col: tok.col,
        })
    }

    fn enter(&mut self, t: &Token) -> Result<(), ParseError> {
        self.depth += 1;
        if self.depth > MAX_PARSE_DEPTH {
            return Err(ParseError::new(
                Code::TooDeep,
                t.line,
                t.col,
                "brackets nest too deeply",
                "flatten it with named statements",
            ));
        }
        Ok(())
    }

    fn expr(&mut self) -> Result<Expr, ParseError> {
        let t = self.peek().clone();
        self.enter(&t)?;
        let r = self.expr_inner();
        self.depth -= 1;
        r
    }

    fn expr_inner(&mut self) -> Result<Expr, ParseError> {
        let c = self.orx()?;
        if self.is_p("?") {
            let q = self.next();
            self.expr()?;
            self.expect_p(":", "")?;
            self.expr()?;
            return Ok(Expr {
                kind: ExprKind::Ternary,
                line: q.line,
                col: q.col,
            });
        }
        Ok(c)
    }

    fn binary(&mut self, op: &Token, a: Expr, b: Expr) -> Result<Expr, ParseError> {
        self.operators += 1;
        if self.operators > MAX_OPERATORS {
            return Err(ParseError::new(
                Code::TooDeep,
                op.line,
                op.col,
                "too many operators in one statement",
                "work the value out before it reaches the page",
            ));
        }
        let Tok::P(p) = &op.tok else {
            return Ok(a);
        };
        Ok(Expr {
            kind: ExprKind::Op {
                op: (*p).to_string(),
                a: Box::new(a),
                b: Box::new(b),
            },
            line: op.line,
            col: op.col,
        })
    }

    fn orx(&mut self) -> Result<Expr, ParseError> {
        let mut a = self.andx()?;
        while self.is_p("||") {
            let o = self.next();
            let b = self.andx()?;
            a = self.binary(&o, a, b)?;
        }
        Ok(a)
    }

    fn andx(&mut self) -> Result<Expr, ParseError> {
        let mut a = self.cmp()?;
        while self.is_p("&&") {
            let o = self.next();
            let b = self.cmp()?;
            a = self.binary(&o, a, b)?;
        }
        Ok(a)
    }

    fn cmp(&mut self) -> Result<Expr, ParseError> {
        let a = self.add()?;
        if ["==", "!=", "<", ">", "<=", ">="]
            .iter()
            .any(|p| self.is_p(p))
        {
            let o = self.next();
            let b = self.add()?;
            return self.binary(&o, a, b);
        }
        Ok(a)
    }

    fn add(&mut self) -> Result<Expr, ParseError> {
        let mut a = self.unary()?;
        while ["+", "-", "*", "/", "%"].iter().any(|p| self.is_p(p)) {
            let o = self.next();
            let b = self.unary()?;
            a = self.binary(&o, a, b)?;
        }
        Ok(a)
    }

    fn unary(&mut self) -> Result<Expr, ParseError> {
        if self.is_p("!") {
            let o = self.next();
            let t = self.peek().clone();
            self.enter(&t)?;
            let a = self.unary();
            self.depth -= 1;
            return Ok(Expr {
                kind: ExprKind::Not(Box::new(a?)),
                line: o.line,
                col: o.col,
            });
        }
        if self.is_p("-") && matches!(self.peek_at(1).tok, Tok::Num { .. }) {
            let o = self.next();
            let n = self.next();
            if let Tok::Num { value, int } = n.tok {
                return Ok(Expr {
                    kind: ExprKind::Num { value: -value, int },
                    line: o.line,
                    col: o.col,
                });
            }
        }
        self.primary()
    }

    fn primary(&mut self) -> Result<Expr, ParseError> {
        let tok = self.next();
        let (line, col) = (tok.line, tok.col);
        let mk = |kind| Ok(Expr { kind, line, col });
        match &tok.tok {
            Tok::Str(s) => mk(ExprKind::Str(s.clone())),
            Tok::Raw(s) => mk(ExprKind::Raw(s.clone())),
            Tok::Num { value, int } => mk(ExprKind::Num {
                value: *value,
                int: *int,
            }),
            Tok::P("(") => {
                let e = self.expr()?;
                self.expect_p(")", "")?;
                Ok(e)
            }
            Tok::P("[") => {
                let items = self.items("]")?;
                mk(ExprKind::List(items))
            }
            Tok::P("{") => self.mapx(&tok),
            Tok::Id(w) => {
                let w = w.clone();
                if w == "true" || w == "false" {
                    return mk(ExprKind::Bool(w == "true"));
                }
                if w == "null" {
                    return mk(ExprKind::Null);
                }
                if self.is_p("(") {
                    self.next();
                    let (pos, named) = self.args()?;
                    let call = Call {
                        name: w.clone(),
                        pos,
                        named,
                    };
                    return if w.chars().next().is_some_and(|c| c.is_uppercase()) {
                        mk(ExprKind::Comp(call))
                    } else {
                        mk(ExprKind::Fn(call))
                    };
                }
                if w == "data" || w == "item" {
                    let mut parts = Vec::new();
                    while self.is_p(".") {
                        self.next();
                        let p = self.next();
                        match &p.tok {
                            Tok::Id(s) => parts.push(s.clone()),
                            Tok::Num { value, int } => parts.push(if *int {
                                format!("{}", *value as i64)
                            } else {
                                format!("{value}")
                            }),
                            _ => {
                                return Err(ParseError::new(
                                    Code::Syntax,
                                    p.line,
                                    p.col,
                                    "expected a field name after '.'",
                                    "",
                                ))
                            }
                        }
                    }
                    if self.is_p("[") {
                        let b = self.peek();
                        return Err(ParseError::new(
                            Code::Syntax,
                            b.line,
                            b.col,
                            "indexing with [ ] is not in blocks/1",
                            "put the value you need in its own field of the snapshot, for example data.first_order ([0] is not available)",
                        ));
                    }
                    let root = if w == "data" {
                        PathRoot::Data
                    } else {
                        PathRoot::Item
                    };
                    return mk(ExprKind::Path { root, parts });
                }
                // `p.a.b` is one name with dots, which no statement can have.
                if self.is_p(".") && self.params.contains(&w) {
                    let mut path = w;
                    while self.is_p(".") {
                        self.next();
                        let p = self.next();
                        let Tok::Id(part) = &p.tok else {
                            return Err(ParseError::new(
                                Code::Syntax,
                                p.line,
                                p.col,
                                "expected a field name after '.'",
                                "",
                            ));
                        };
                        path.push('.');
                        path.push_str(part);
                    }
                    return mk(ExprKind::Ref(path));
                }
                if self.is_p(".") {
                    return Err(ParseError::new(
                        Code::Syntax,
                        line,
                        col,
                        format!("'{w}.' is not a data path"),
                        "data paths start with data. (snapshot) or item. (current row)",
                    ));
                }
                mk(ExprKind::Ref(w))
            }
            _ => Err(ParseError::new(
                Code::Syntax,
                line,
                col,
                format!("expected a value, found {}", describe(&tok)),
                "",
            )),
        }
    }

    fn items(&mut self, close: &str) -> Result<Vec<Expr>, ParseError> {
        let mut items = Vec::new();
        loop {
            if self.is_p(close) {
                self.next();
                return Ok(items);
            }
            items.push(self.expr()?);
            if self.is_p(",") {
                self.next();
                continue;
            }
            if self.is_p(close) {
                self.next();
                return Ok(items);
            }
            let t = self.peek();
            return Err(ParseError::new(
                Code::Syntax,
                t.line,
                t.col,
                format!("expected ',' or '{close}', found {}", describe(t)),
                "separate items with commas",
            ));
        }
    }

    fn mapx(&mut self, open: &Token) -> Result<Expr, ParseError> {
        let mut entries = Vec::new();
        loop {
            if self.is_p("}") {
                self.next();
                return Ok(Expr {
                    kind: ExprKind::Map(entries),
                    line: open.line,
                    col: open.col,
                });
            }
            let k = self.next();
            let key = match &k.tok {
                Tok::Id(s) | Tok::Str(s) => s.clone(),
                Tok::Num { value, int } => {
                    if *int {
                        format!("{}", *value as i64)
                    } else {
                        format!("{value}")
                    }
                }
                _ => {
                    return Err(ParseError::new(
                        Code::Syntax,
                        k.line,
                        k.col,
                        "expected a key",
                        "write {key: value}",
                    ))
                }
            };
            if self.is_p("=") {
                return Err(ParseError::new(
                    Code::Syntax,
                    k.line,
                    k.col,
                    "map entries use ':'",
                    format!("write {key}: value"),
                ));
            }
            self.expect_p(":", "write {key: value}")?;
            let value = self.expr()?;
            entries.push(MapEntry {
                key,
                value,
                line: k.line,
                col: k.col,
            });
            if self.is_p(",") {
                self.next();
                continue;
            }
            if self.is_p("}") {
                continue;
            }
            let t = self.peek();
            return Err(ParseError::new(
                Code::Syntax,
                t.line,
                t.col,
                format!("expected ',' or '}}', found {}", describe(t)),
                "separate entries with commas",
            ));
        }
    }

    fn args(&mut self) -> Result<(Vec<Expr>, Vec<Named>), ParseError> {
        let (mut pos, mut named) = (Vec::new(), Vec::new());
        loop {
            if self.is_p(")") {
                self.next();
                return Ok((pos, named));
            }
            let tok = self.peek().clone();
            let is_id = matches!(tok.tok, Tok::Id(_));
            if is_id && (self.is_p_at(1, ":") || self.is_p_at(1, "=")) {
                let Tok::Id(name) = &tok.tok else {
                    return Err(ParseError::new(
                        Code::Syntax,
                        tok.line,
                        tok.col,
                        "expected a name",
                        "",
                    ));
                };
                if self.is_p_at(1, "=") {
                    return Err(ParseError::new(
                        Code::Syntax,
                        tok.line,
                        tok.col,
                        "named arguments use ':'",
                        format!("write {name}: value"),
                    ));
                }
                self.next();
                self.next();
                let value = self.expr()?;
                named.push(Named {
                    name: name.clone(),
                    value,
                    line: tok.line,
                    col: tok.col,
                });
            } else {
                let e = self.expr()?;
                if !named.is_empty() {
                    return Err(ParseError::new(
                        Code::PositionalAfterNamed,
                        e.line,
                        e.col,
                        "a positional argument comes after a named one",
                        "put positional arguments first, or name this one",
                    ));
                }
                pos.push(e);
            }
            if self.is_p(",") {
                self.next();
                continue;
            }
            if self.is_p(")") {
                continue;
            }
            let t = self.peek();
            return Err(ParseError::new(
                Code::Syntax,
                t.line,
                t.col,
                format!("expected ',' or ')', found {}", describe(t)),
                "separate arguments with commas; close every bracket",
            ));
        }
    }
}
