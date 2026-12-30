//! The parsed program: statements of `name = Expr`.

/// A whole program, statements in source order.
#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub stmts: Vec<Stmt>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stmt {
    pub name: String,
    pub expr: Expr,
    pub line: u32,
    pub col: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub line: u32,
    pub col: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathRoot {
    Data,
    Item,
}

impl PathRoot {
    pub fn as_str(self) -> &'static str {
        match self {
            PathRoot::Data => "data",
            PathRoot::Item => "item",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    /// A `"..."` string (escapes resolved; `{...}` interpolation not yet read).
    Str(String),
    /// A `"""..."""` string.
    Raw(String),
    Num {
        value: f64,
        int: bool,
    },
    Bool(bool),
    Null,
    List(Vec<Expr>),
    Map(Vec<MapEntry>),
    /// `Name(...)` with an upper-case first letter.
    Comp(Call),
    /// `name(...)` with a lower-case first letter: a format call.
    Fn(Call),
    Path {
        root: PathRoot,
        parts: Vec<String>,
    },
    Ref(String),
    /// A binary operator (`== != < > <= >= && || + - * / %`), kept so the checker can refuse it
    /// with a hint outside `when:`.
    Op {
        op: String,
        a: Box<Expr>,
        b: Box<Expr>,
    },
    Not(Box<Expr>),
    Ternary,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MapEntry {
    pub key: String,
    pub value: Expr,
    pub line: u32,
    pub col: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub name: String,
    pub pos: Vec<Expr>,
    pub named: Vec<Named>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Named {
    pub name: String,
    pub value: Expr,
    pub line: u32,
    pub col: u32,
}

/// `Name(a, b) = Piece(...)`, an own block as it is written (full-apps FA-R310). The names are
/// for the reader to judge.
#[derive(Debug, Clone, PartialEq)]
pub struct Define {
    pub name: String,
    pub params: Vec<String>,
    pub expr: Expr,
    pub line: u32,
    pub col: u32,
}
