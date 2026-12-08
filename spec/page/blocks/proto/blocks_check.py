#!/usr/bin/env python3
"""blocks_check.py - prototype parser and checker for the Blocks format `blocks/1`.

Stdlib only. Research prototype for VAM (not the Rust implementation).

Usage:
  python3 -I blocks_check.py page.blocks [--manifest page.json] [--schema data.schema.json]
                             [--data snapshot.json] [--kind app|card] [--patch edit.blocks]
                             [--print-merged] [--json] [--catalog]

Exit code 0 when there are no errors (warnings allowed), 1 when there is any error,
2 on bad command-line use or unreadable files.

Error line format (text mode):
  error page.blocks:5:31 /table/columns/2/value bad_path: <message>. Fix: <suggestion>
"""

import difflib
import json
import re
import sys

FORMAT_ID = "blocks/1"

# ---------------------------------------------------------------------------
# Catalog: the single source of truth for components and props.
#
# Prop types:
#   text      string literal (may interpolate {path} or {fmt(path)}), or a value expression
#   string    plain string literal, no interpolation, no binding
#   name      field or action name literal: [a-z][a-z0-9_]{0,39}
#   value     scalar value: literal, data/item path, or format call
#   num       number literal or path to a number
#   bool      true / false
#   boolv     true / false or a path to a boolean
#   int:A-B   integer literal in range
#   enum:a|b  one of the given string literals
#   tone      tone token
#   tonemap   tone token, or a map {value: tone} chosen by the value (key _ = default)
#   size      small | medium | large
#   gap       small | medium | large
#   children  list of components
#   source    data path to an array (rows for item.*)
#   cols      list of Col
#   tabs      list of Tab
#   fields    list of form fields (Input, Number, Select, Date, Toggle)
#   buttons   list of Button
#   template  one component, evaluated per row with item.*
#   cell      a value, or one of Badge, Link, Progress, Text
#   series    a value, or a list of values (one per series)
#   strlist   list of string literals
#   options   list of string literals, or a data path to an array of strings or {value, label}
#   vmap      map {field: value} of values sent with an action
#   url       https:// or mailto: string literal, or a data path to a string
#   asset     relative workspace path string literal (no .., no leading /)
#   html      string literal (normally """triple-quoted"""), checked by the page cleaner
#   cond      condition: comparisons, !, &&, ||, parentheses over paths and literals
# ---------------------------------------------------------------------------

TONES = ["neutral", "accent", "muted", "info", "success", "warning", "danger"]
SIZES = ["small", "medium", "large"]
FIELD_COMPONENTS = ["Input", "Number", "Select", "Date", "Toggle"]
CELL_COMPONENTS = ["Badge", "Link", "Progress", "Text"]

COMMON = {"when": "cond", "span": "int:1-4"}

def P(t, req=False, default=None, doc=""):
    return {"type": t, "required": req, "default": default, "doc": doc}

CATALOG = {
    # ---- layout
    "Page": {"group": "Layout", "pos": ["title", "children"], "props": {
        "title": P("text", True, doc="page or card title"),
        "children": P("children", True),
        "subtitle": P("text"),
        "updated": P("value", doc="data path to an ISO datetime; shows 'Updated 5 min ago'"),
    }, "doc": "The entry. `root` must be a Page. A card is a Page shown in a dashboard tile."},
    "Section": {"group": "Layout", "pos": ["title", "children"], "props": {
        "title": P("text", True), "children": P("children", True),
        "subtitle": P("text"), "collapsed": P("bool", default=False, doc="starts folded (details)"),
    }, "doc": "Titled group. Use Column for an untitled group."},
    "Row": {"group": "Layout", "pos": ["children"], "props": {
        "children": P("children", True), "gap": P("gap", default="medium"),
        "align": P("enum:start|center|end|between", default="start"),
    }, "doc": "Side by side. Wraps when narrow; on a phone each child takes a full line (Buttons and Badges stay inline)."},
    "Column": {"group": "Layout", "pos": ["children"], "props": {
        "children": P("children", True), "gap": P("gap", default="medium"),
    }, "doc": "Stacked, untitled."},
    "Grid": {"group": "Layout", "pos": ["children"], "props": {
        "children": P("children", True), "cols": P("int:1-4", default=2),
        "gap": P("gap", default="medium"),
    }, "doc": "Equal columns. On a phone: 1 column (2 when every child is a Stat). Children may set span."},
    "Tabs": {"group": "Layout", "pos": ["tabs"], "props": {"tabs": P("tabs", True)},
             "doc": "One Tab visible at a time (no script; pure HTML state)."},
    "Tab": {"group": "Layout", "pos": ["label", "children"], "painted": False, "props": {
        "label": P("text", True), "children": P("children", True),
    }, "doc": "Only inside Tabs."},
    # ---- content
    "Heading": {"group": "Content", "pos": ["text"], "props": {
        "text": P("text", True), "level": P("int:1-3", default=2)}, "doc": ""},
    "Text": {"group": "Content", "pos": ["text"], "props": {
        "text": P("text", True), "tone": P("tone", default="neutral"), "size": P("size", default="medium"),
    }, "doc": "Plain text. No markdown, no HTML."},
    "Stat": {"group": "Content", "pos": ["label", "value"], "props": {
        "label": P("text", True), "value": P("value", True),
        "delta": P("value", doc="change; coloured by sign"),
        "good": P("enum:up|down", default="up", doc="which delta direction is good"),
        "hint": P("text"), "tone": P("tone", default="neutral"),
    }, "doc": "Big number with a label."},
    "Badge": {"group": "Content", "pos": ["text"], "props": {
        "text": P("value", True), "tone": P("tonemap", default="neutral"),
    }, "doc": "Short label. tone may map values: tone: {paid: \"success\", late: \"danger\", _: \"muted\"}."},
    "Progress": {"group": "Content", "pos": ["value"], "props": {
        "value": P("num", True), "max": P("num", default=100), "label": P("text"),
        "tone": P("tone", default="accent"),
    }, "doc": "Bar from 0 to max."},
    "KeyValue": {"group": "Content", "pos": ["label", "value"], "props": {
        "label": P("text", True), "value": P("value", True)}, "doc": "One label: value line. Stack several in a Column."},
    "Image": {"group": "Content", "pos": ["src", "alt"], "props": {
        "src": P("asset", True), "alt": P("string", True), "size": P("size", default="medium"),
    }, "doc": "Workspace image file only."},
    "Link": {"group": "Content", "pos": ["label", "url"], "props": {
        "label": P("text", True), "url": P("url", True)}, "doc": "Opens after a host-drawn confirm."},
    # ---- data
    "Table": {"group": "Data", "pos": ["rows", "columns"], "props": {
        "rows": P("source", True), "columns": P("cols", True),
        "actions": P("buttons", doc="row buttons; item.* is the row"),
        "empty": P("text", default="Nothing yet"), "search": P("bool", default=False),
        "sort": P("bool", default=True), "limit": P("int:1-200", default=50),
    }, "doc": "Rows from data. On a phone the table scrolls sideways."},
    "Col": {"group": "Data", "pos": ["label", "value"], "painted": False, "props": {
        "label": P("text", True), "value": P("cell", True),
        "align": P("enum:start|center|end", doc="default: end for numbers, start otherwise"),
    }, "doc": "Only inside Table columns."},
    "List": {"group": "Data", "pos": ["rows", "template"], "props": {
        "rows": P("source", True), "template": P("template", True),
        "empty": P("text", default="Nothing yet"), "limit": P("int:1-200", default=50),
    }, "doc": "Repeats template per row, with dividers."},
    # ---- charts (SVG made on the server)
    "BarChart": {"group": "Charts", "pos": ["rows", "x", "y"], "props": {
        "rows": P("source", True), "x": P("field", True), "y": P("series", True),
        "names": P("strlist", doc="series names, same order as y"), "stacked": P("bool", default=False),
        "horizontal": P("bool", default=False), "height": P("size", default="medium"),
    }, "doc": ""},
    "LineChart": {"group": "Charts", "pos": ["rows", "x", "y"], "props": {
        "rows": P("source", True), "x": P("field", True), "y": P("series", True),
        "names": P("strlist"), "area": P("bool", default=False), "height": P("size", default="medium"),
    }, "doc": ""},
    "PieChart": {"group": "Charts", "pos": ["rows", "label", "value"], "props": {
        "rows": P("source", True), "label": P("field", True), "value": P("fieldnum", True),
        "donut": P("bool", default=False), "height": P("size", default="medium"),
    }, "doc": ""},
    # ---- actions and forms
    "Form": {"group": "Actions", "pos": ["action", "fields"], "props": {
        "action": P("name", True), "fields": P("fields", True),
        "submit": P("text", default="Save"), "values": P("vmap", doc="extra fixed values sent"),
        "confirm": P("text", doc="asks before sending"), "tone": P("enum:accent|neutral|danger", default="accent"),
    }, "doc": "Sends its field values to the action."},
    "Input": {"group": "Actions", "pos": ["name", "label"], "field": True, "props": {
        "name": P("name", True), "label": P("text", True), "required": P("bool", default=False),
        "placeholder": P("string"), "value": P("value", doc="starting value"),
        "multiline": P("bool", default=False), "maxLength": P("int:1-4000"),
    }, "doc": "Text field."},
    "Number": {"group": "Actions", "pos": ["name", "label"], "field": True, "props": {
        "name": P("name", True), "label": P("text", True), "required": P("bool", default=False),
        "min": P("num"), "max": P("num"), "step": P("num"), "value": P("num"), "placeholder": P("string"),
    }, "doc": ""},
    "Select": {"group": "Actions", "pos": ["name", "label", "options"], "field": True, "props": {
        "name": P("name", True), "label": P("text", True), "options": P("options", True),
        "required": P("bool", default=False), "value": P("value"), "placeholder": P("string"),
    }, "doc": ""},
    "Date": {"group": "Actions", "pos": ["name", "label"], "field": True, "props": {
        "name": P("name", True), "label": P("text", True), "required": P("bool", default=False),
        "value": P("value"), "min": P("string"), "max": P("string"),
    }, "doc": "Sends YYYY-MM-DD."},
    "Toggle": {"group": "Actions", "pos": ["name", "label"], "field": True, "props": {
        "name": P("name", True), "label": P("text", True), "value": P("boolv"),
    }, "doc": "Sends true or false."},
    "Button": {"group": "Actions", "pos": ["label", "action"], "props": {
        "label": P("text", True), "action": P("name", True), "values": P("vmap"),
        "confirm": P("text"), "tone": P("enum:accent|neutral|danger", default="accent"),
    }, "doc": "Sends values to the action. Not inside a Form."},
    # ---- escape hatch
    "Html": {"group": "Escape", "pos": ["html"], "props": {"html": P("html", True)},
             "doc": "Raw HTML and CSS for what the list lacks. Static: no data, no actions. Cleaned at publish."},
}

FORMATS = {
    # name: (arg types after the first, first-arg kinds)
    "money": {"args": ["string"], "first": "number", "doc": "money(v) or money(v, \"EUR\")"},
    "number": {"args": ["int:0-6"], "first": "number", "doc": "number(v) or number(v, 1)"},
    "percent": {"args": ["int:0-6"], "first": "number", "doc": "percent(v): v is a fraction, 0.25 shows 25%"},
    "date": {"args": [], "first": "string", "doc": "date(v): ISO date or datetime"},
    "datetime": {"args": [], "first": "string", "doc": "datetime(v)"},
    "ago": {"args": [], "first": "string", "doc": "ago(v): '3 days ago'"},
}

RESERVED = {"data", "item", "true", "false", "null"} | set(FORMATS)
NAME_RE = re.compile(r"^[a-z][a-z0-9_]{0,39}$")
TOKEN_HINTS = {"red": "danger", "error": "danger", "green": "success", "ok": "success",
               "blue": "accent", "primary": "accent", "brand": "accent", "grey": "muted",
               "gray": "muted", "secondary": "muted", "yellow": "warning", "orange": "warning",
               "amber": "warning", "default": "neutral", "normal": "neutral",
               "sm": "small", "md": "medium", "lg": "large", "big": "large"}
STYLE_PROPS = {"color", "colour", "style", "class", "css", "background", "bg", "font",
               "width", "height_px", "padding", "margin", "variant"}

LIMITS = {
    "app": {"bytes": 65536, "statements": 400, "nodes": 2000, "depth": 16, "children": 60,
            "html_bytes": 32768, "string": 2000, "actions": 32},
    "card": {"bytes": 16384, "statements": 80, "nodes": 400, "depth": 16, "children": 40,
             "html_bytes": 8192, "string": 2000, "actions": 8},
}
MAX_COLS, MAX_ROW_ACTIONS, MAX_FIELDS, MAX_TABS, MAX_SERIES = 12, 3, 32, 8, 6
MAX_REPORTED = 20  # diagnostics shown to the model in one round


# ---------------------------------------------------------------------------
# Diagnostics

class Diag:
    def __init__(self, sev, code, path, line, col, message, fix=""):
        self.sev, self.code, self.path, self.line, self.col = sev, code, path, line, col
        self.message, self.fix = message, fix

    def key(self):
        return (self.sev, self.code, self.path, self.line, self.col, self.message)

    def text(self, fname):
        loc = f"{fname}:{self.line}:{self.col}" if self.line else fname
        s = f"{self.sev} {loc} {self.path or '/'} {self.code}: {self.message}"
        if self.fix:
            s += f". Fix: {self.fix}"
        return s

    def as_json(self):
        return {"severity": self.sev, "code": self.code, "path": self.path or "/",
                "line": self.line, "col": self.col, "message": self.message, "fix": self.fix}


class ParseError(Exception):
    def __init__(self, code, line, col, message, fix=""):
        super().__init__(message)
        self.code, self.line, self.col, self.message, self.fix = code, line, col, message, fix


def nearest(word, options, n=3):
    m = difflib.get_close_matches(word, list(options), n=n, cutoff=0.6)
    return m


# ---------------------------------------------------------------------------
# Lexer

PUNCT2 = ["==", "!=", "<=", ">=", "&&", "||"]
PUNCT1 = "=()[]{},:.!<>+-*/?%"


class Tok:
    __slots__ = ("kind", "val", "line", "col")

    def __init__(self, kind, val, line, col):
        self.kind, self.val, self.line, self.col = kind, val, line, col

    def __repr__(self):
        return f"{self.kind}:{self.val!r}@{self.line}:{self.col}"


def lex(src):
    toks = []
    i, line, col, depth = 0, 1, 1, 0
    n = len(src)

    def adv(k):
        nonlocal i, line, col
        for _ in range(k):
            if src[i] == "\n":
                line += 1
                col = 1
            else:
                col += 1
            i += 1

    while i < n:
        c = src[i]
        if c == "\r":
            adv(1)
            continue
        if c in " \t":
            adv(1)
            continue
        if c == "#" or src.startswith("//", i):
            while i < n and src[i] != "\n":
                adv(1)
            continue
        if c == "\n":
            if depth == 0:
                toks.append(Tok("NL", "\n", line, col))
            adv(1)
            continue
        sl, sc = line, col
        if src.startswith('"""', i):
            j = src.find('"""', i + 3)
            if j < 0:
                raise ParseError("unterminated_string", sl, sc, "a \"\"\" string is not closed",
                                 "close it with \"\"\"")
            val = src[i + 3:j]
            adv(j + 3 - i)
            toks.append(Tok("RAW", val, sl, sc))
            continue
        if c == '"':
            j = i + 1
            buf = []
            while True:
                if j >= n or src[j] == "\n":
                    raise ParseError("unterminated_string", sl, sc, "string is not closed on this line",
                                     "close it with \"; use \"\"\"...\"\"\" for text over several lines")
                ch = src[j]
                if ch == "\\":
                    if j + 1 >= n:
                        raise ParseError("unterminated_string", sl, sc, "string is not closed", "")
                    e = src[j + 1]
                    if e in '"\\/':
                        buf.append(e)
                        j += 2
                    elif e == "n":
                        buf.append("\n")
                        j += 2
                    elif e == "t":
                        buf.append("\t")
                        j += 2
                    elif e == "u" and re.match(r"[0-9a-fA-F]{4}", src[j + 2:j + 6] or ""):
                        buf.append(chr(int(src[j + 2:j + 6], 16)))
                        j += 6
                    else:
                        raise ParseError("bad_string", line, col + (j - i), f"unknown escape \\{e}",
                                         "use \\\" \\\\ \\n \\t or \\uXXXX")
                    continue
                if ch == '"':
                    break
                buf.append(ch)
                j += 1
            adv(j + 1 - i)
            toks.append(Tok("STR", "".join(buf), sl, sc))
            continue
        if c == "'" or c == "`":
            raise ParseError("bad_string", sl, sc, f"strings use double quotes, not {c}",
                             "write \"text\"")
        m = re.match(r"\d+(\.\d+)?", src[i:])
        if m:
            txt = m.group(0)
            adv(len(txt))
            toks.append(Tok("NUM", float(txt) if "." in txt else int(txt), sl, sc))
            continue
        m = re.match(r"[A-Za-z_][A-Za-z0-9_]*", src[i:])
        if m:
            w = m.group(0)
            adv(len(w))
            toks.append(Tok("ID", w, sl, sc))
            continue
        two = src[i:i + 2]
        if two in PUNCT2:
            adv(2)
            toks.append(Tok("P", two, sl, sc))
            continue
        if c in "&|":
            raise ParseError("syntax", sl, sc, f"single '{c}'", f"write '{c}{c}'")
        if c in PUNCT1:
            if c in "([{":
                depth += 1
            elif c in ")]}":
                depth = max(0, depth - 1)
            adv(1)
            toks.append(Tok("P", c, sl, sc))
            continue
        if c == ";":
            raise ParseError("syntax", sl, sc, "';' is not used", "end each statement with a new line")
        if c == "$":
            raise ParseError("syntax", sl, sc, "$state is not in blocks/1",
                             "keep state in the handler; read values with data.*")
        if c == "@":
            raise ParseError("syntax", sl, sc, "'@' calls are not in blocks/1",
                             "use Button(label, \"action\") or Form(\"action\", [...])")
        raise ParseError("syntax", sl, sc, f"unexpected character {c!r}", "")
    toks.append(Tok("NL", "\n", line, col))
    toks.append(Tok("EOF", None, line, col))
    return toks


# ---------------------------------------------------------------------------
# AST

class Node:
    def __init__(self, kind, line, col, **kw):
        self.kind, self.line, self.col = kind, line, col
        self.__dict__.update(kw)


class Parser:
    def __init__(self, toks):
        self.t, self.i = toks, 0

    def peek(self, k=0):
        return self.t[self.i + k]

    def next(self):
        tok = self.t[self.i]
        self.i += 1
        return tok

    def is_p(self, v, k=0):
        tok = self.peek(k)
        return tok.kind == "P" and tok.val == v

    def expect_p(self, v, fix=""):
        tok = self.next()
        if not (tok.kind == "P" and tok.val == v):
            got = "end of line" if tok.kind == "NL" else ("end of file" if tok.kind == "EOF" else repr(tok.val))
            raise ParseError("syntax", tok.line, tok.col, f"expected '{v}', found {got}", fix)
        return tok

    def program(self):
        stmts = []
        while True:
            while self.peek().kind == "NL":
                self.next()
            if self.peek().kind == "EOF":
                break
            stmts.append(self.statement())
        return stmts

    def statement(self):
        tok = self.next()
        if tok.kind != "ID":
            raise ParseError("syntax", tok.line, tok.col, "a statement starts with a name",
                             "write name = Component(...)")
        if self.is_p(":"):
            raise ParseError("syntax", tok.line, tok.col, "statements use '=' not ':'",
                             f"write {tok.val} = ...")
        self.expect_p("=", f"write {tok.val} = Component(...)")
        if self.peek().kind == "ID" and self.peek().val == "null" and self.peek(1).kind == "NL":
            nt = self.next()
            expr = Node("null", nt.line, nt.col)
        else:
            expr = self.expr()
        end = self.next()
        if end.kind != "NL":
            raise ParseError("syntax", end.line, end.col,
                             f"unexpected {end.val!r} after the end of the statement",
                             "one statement per line; check for a missing comma or bracket")
        return Node("stmt", tok.line, tok.col, name=tok.val, expr=expr)

    # expression grammar (operators parsed so the checker can refuse them with a clear message)
    def expr(self):
        c = self.orx()
        if self.is_p("?"):
            q = self.next()
            a = self.expr()
            self.expect_p(":")
            b = self.expr()
            return Node("ternary", q.line, q.col, cond=c, a=a, b=b)
        return c

    def orx(self):
        a = self.andx()
        while self.is_p("||"):
            o = self.next()
            a = Node("op", o.line, o.col, op="||", a=a, b=self.andx())
        return a

    def andx(self):
        a = self.cmp()
        while self.is_p("&&"):
            o = self.next()
            a = Node("op", o.line, o.col, op="&&", a=a, b=self.cmp())
        return a

    def cmp(self):
        a = self.add()
        tok = self.peek()
        if tok.kind == "P" and tok.val in ("==", "!=", "<", ">", "<=", ">="):
            o = self.next()
            b = self.add()
            return Node("op", o.line, o.col, op=o.val, a=a, b=b)
        return a

    def add(self):
        a = self.unary()
        while self.peek().kind == "P" and self.peek().val in ("+", "-", "*", "/", "%"):
            o = self.next()
            a = Node("op", o.line, o.col, op=o.val, a=a, b=self.unary())
        return a

    def unary(self):
        if self.is_p("!"):
            o = self.next()
            return Node("not", o.line, o.col, a=self.unary())
        if self.is_p("-") and self.peek(1).kind == "NUM":
            o = self.next()
            n = self.next()
            return Node("lit", o.line, o.col, value=-n.val, lt="num")
        return self.primary()

    def primary(self):
        tok = self.next()
        if tok.kind == "STR":
            return Node("lit", tok.line, tok.col, value=tok.val, lt="str")
        if tok.kind == "RAW":
            return Node("lit", tok.line, tok.col, value=tok.val, lt="raw")
        if tok.kind == "NUM":
            return Node("lit", tok.line, tok.col, value=tok.val, lt="num")
        if tok.kind == "P" and tok.val == "(":
            e = self.expr()
            self.expect_p(")")
            return e
        if tok.kind == "P" and tok.val == "[":
            items = self.items("]")
            return Node("list", tok.line, tok.col, items=items)
        if tok.kind == "P" and tok.val == "{":
            return self.mapx(tok)
        if tok.kind == "ID":
            w = tok.val
            if w in ("true", "false"):
                return Node("lit", tok.line, tok.col, value=(w == "true"), lt="bool")
            if w == "null":
                return Node("lit", tok.line, tok.col, value=None, lt="null")
            if self.is_p("("):
                self.next()
                pos, named = self.args()
                if w[0].isupper():
                    return Node("comp", tok.line, tok.col, name=w, pos=pos, named=named)
                return Node("fn", tok.line, tok.col, name=w, pos=pos, named=named)
            if w in ("data", "item"):
                parts = []
                while self.is_p("."):
                    self.next()
                    p = self.next()
                    if p.kind not in ("ID", "NUM"):
                        raise ParseError("syntax", p.line, p.col, "expected a field name after '.'", "")
                    parts.append(str(p.val))
                if self.is_p("["):
                    b = self.peek()
                    raise ParseError("syntax", b.line, b.col, "indexing with [ ] is not in blocks/1",
                                     "put the value you need in its own field of the snapshot")
                return Node("path", tok.line, tok.col, root=w, parts=parts)
            if self.is_p("."):
                raise ParseError("syntax", tok.line, tok.col,
                                 f"'{w}.' is not a data path",
                                 "data paths start with data. (snapshot) or item. (current row)")
            return Node("ref", tok.line, tok.col, name=w)
        got = "end of line" if tok.kind == "NL" else repr(tok.val)
        raise ParseError("syntax", tok.line, tok.col, f"expected a value, found {got}", "")

    def items(self, close):
        items = []
        while True:
            if self.is_p(close):
                self.next()
                return items
            items.append(self.expr())
            if self.is_p(","):
                self.next()
                continue
            if self.is_p(close):
                self.next()
                return items
            tok = self.peek()
            raise ParseError("syntax", tok.line, tok.col,
                             f"expected ',' or '{close}', found {tok.val!r}", "separate items with commas")

    def mapx(self, open_tok):
        pairs = []
        while True:
            if self.is_p("}"):
                self.next()
                return Node("map", open_tok.line, open_tok.col, pairs=pairs)
            k = self.next()
            if k.kind not in ("ID", "STR", "NUM"):
                raise ParseError("syntax", k.line, k.col, "expected a key", "write {key: value}")
            if self.is_p("="):
                raise ParseError("syntax", k.line, k.col, "map entries use ':'", f"write {k.val}: value")
            self.expect_p(":", "write {key: value}")
            v = self.expr()
            pairs.append((str(k.val), v, k.line, k.col))
            if self.is_p(","):
                self.next()
                continue
            if self.is_p("}"):
                continue
            tok = self.peek()
            raise ParseError("syntax", tok.line, tok.col, f"expected ',' or '}}', found {tok.val!r}",
                             "separate entries with commas")

    def args(self):
        pos, named = [], []
        while True:
            if self.is_p(")"):
                self.next()
                return pos, named
            tok = self.peek()
            if tok.kind == "ID" and (self.is_p(":", 1) or self.is_p("=", 1)) and not self.is_p("==", 1):
                if self.is_p("=", 1):
                    raise ParseError("syntax", tok.line, tok.col, "named arguments use ':'",
                                     f"write {tok.val}: value")
                self.next()
                self.next()
                named.append((tok.val, self.expr(), tok.line, tok.col))
            else:
                e = self.expr()
                if named:
                    raise ParseError("positional_after_named", e.line, e.col,
                                     "a positional argument comes after a named one",
                                     "put positional arguments first, or name this one")
                pos.append(e)
            if self.is_p(","):
                self.next()
                continue
            if self.is_p(")"):
                continue
            tok = self.peek()
            got = "end of line" if tok.kind == "NL" else repr(tok.val)
            raise ParseError("syntax", tok.line, tok.col, f"expected ',' or ')', found {got}",
                             "separate arguments with commas; close every bracket")


def parse(src):
    return Parser(lex(src)).program()


# ---------------------------------------------------------------------------
# Schema helpers (JSON Schema subset: type, properties, items, enum, format)

def stype(s):
    if not isinstance(s, dict):
        return None
    t = s.get("type")
    if isinstance(t, list):
        t = [x for x in t if x != "null"]
        return t[0] if len(t) == 1 else None
    return t


def infer_schema(v):
    if isinstance(v, bool):
        return {"type": "boolean"}
    if isinstance(v, int):
        return {"type": "integer"}
    if isinstance(v, float):
        return {"type": "number"}
    if isinstance(v, str):
        return {"type": "string"}
    if v is None:
        return {}
    if isinstance(v, list):
        if not v:
            return {"type": "array"}
        merged = {}
        for el in v[:20]:
            s = infer_schema(el)
            if not merged:
                merged = s
            elif merged.get("type") == "object" and s.get("type") == "object":
                for k, ps in s.get("properties", {}).items():
                    merged["properties"].setdefault(k, ps)
            elif {merged.get("type"), s.get("type")} == {"integer", "number"}:
                merged = {"type": "number"}
        return {"type": "array", "items": merged}
    if isinstance(v, dict):
        return {"type": "object", "properties": {k: infer_schema(x) for k, x in v.items()}}
    return {}


def num_type(t):
    return t in ("number", "integer")


# ---------------------------------------------------------------------------
# Checker

class Ctx:
    def __init__(self, item=None, item_src=None, parent=None, in_form=False, in_table_actions=False):
        self.item, self.item_src, self.parent = item, item_src, parent
        self.in_form, self.in_table_actions = in_form, in_table_actions

    def with_(self, **kw):
        c = Ctx(self.item, self.item_src, self.parent, self.in_form, self.in_table_actions)
        c.__dict__.update(kw)
        return c


class Checker:
    def __init__(self, stmts, manifest=None, schema=None, kind="app", schema_note=None):
        self.stmts = stmts
        self.manifest, self.schema, self.kind = manifest, schema, kind
        self.lim = LIMITS[kind]
        self.diags, self.seen = [], set()
        self.by_name = {}
        self.used_actions = set()
        self.reached = set()
        self.nodes = 0
        self.stack = []
        self.html_bytes = 0
        self.schema_note = schema_note

    def add(self, sev, code, path, node, msg, fix=""):
        line = getattr(node, "line", 0) if node is not None else 0
        col = getattr(node, "col", 0) if node is not None else 0
        d = Diag(sev, code, path, line, col, msg, fix)
        if d.key() not in self.seen:
            self.seen.add(d.key())
            self.diags.append(d)

    def err(self, code, path, node, msg, fix=""):
        self.add("error", code, path, node, msg, fix)

    def warn(self, code, path, node, msg, fix=""):
        self.add("warning", code, path, node, msg, fix)

    # -- top level
    def run(self):
        if len(self.stmts) > self.lim["statements"]:
            self.err("too_many", "/", None, f"{len(self.stmts)} statements; the {self.kind} limit is "
                     f"{self.lim['statements']}", "split the page or simplify it")
        for s in self.stmts:
            if not NAME_RE.match(s.name):
                fix = f"rename to {s.name.lower()}" if s.name.lower() != s.name else "use a-z, 0-9 and _"
                self.err("bad_name", f"/{s.name}", s, f"statement name '{s.name}' must be lower case "
                         "letters, digits and _, starting with a letter", fix)
            elif s.name in RESERVED:
                self.err("bad_name", f"/{s.name}", s, f"'{s.name}' is a reserved word", "pick another name")
            if s.name in self.by_name:
                self.err("duplicate_name", f"/{s.name}", s,
                         f"'{s.name}' is defined twice (first on line {self.by_name[s.name].line})",
                         "give each statement its own name")
            if s.expr.kind == "null":
                self.err("syntax", f"/{s.name}", s, "name = null only deletes in an edit patch",
                         "remove the line")
            self.by_name[s.name] = s
        root = self.by_name.get("root")
        if root is None:
            self.err("no_root", "/", None, "no statement named root", "add root = Page(\"Title\", [...])")
        else:
            e = root.expr
            if not (e.kind == "comp" and e.name == "Page"):
                self.err("root_not_page", "/root", root, "root must be a Page(...) call",
                         "write root = Page(\"Title\", [...])")
            self.stack.append("root")
            self.reached.add("root")
            self.check_expr(e, "children_item", "/root", Ctx(parent="(root)"), top=True)
            self.stack.pop()
        for s in self.stmts:
            if s.name not in self.reached and s.name != "root" and s.expr.kind != "null":
                self.warn("unused", f"/{s.name}", s, f"'{s.name}' is not reachable from root",
                          "use it in a children list or delete it")
        if self.nodes > self.lim["nodes"]:
            self.err("too_many", "/", None, f"{self.nodes} components; the {self.kind} limit is "
                     f"{self.lim['nodes']}", "simplify the page")
        if self.html_bytes > self.lim["html_bytes"]:
            self.err("too_many", "/", None, f"Html blocks total {self.html_bytes} bytes; limit "
                     f"{self.lim['html_bytes']}", "use components instead of Html")
        if self.manifest is not None:
            acts = (self.manifest.get("actions") or {})
            if len(acts) > self.lim["actions"]:
                self.err("too_many", "/", None, f"{len(acts)} actions in page.json; the {self.kind} "
                         f"limit is {self.lim['actions']}", "")
            for a in acts:
                if a not in self.used_actions:
                    self.warn("unused_action", "/", None, f"page.json action '{a}' is not used by any "
                              "Form or Button", "")
        return self.diags

    # -- resolve references
    def deref(self, e, path):
        """Follow refs to the underlying expression. Returns (expr, path) or (None, path)."""
        seen = []
        while e is not None and e.kind == "ref":
            name = e.name
            if name in self.stack or name in seen:
                self.err("cycle", path, e, f"'{name}' refers back to itself "
                         f"({' -> '.join(self.stack + seen + [name])})", "break the loop")
                return None, path, None
            s = self.by_name.get(name)
            if s is None:
                opts = nearest(name, self.by_name)
                self.err("unknown_ref", path, e, f"no statement named '{name}'",
                         (f"did you mean {', '.join(opts)}?" if opts else f"add {name} = ... or fix the name"))
                return None, path, None
            self.reached.add(name)
            seen.append(name)
            e = s.expr
            path = f"/{name}"
        return e, path, seen

    # -- main dispatcher by expected type
    def check_expr(self, e, ty, path, ctx, top=False):
        if e is None:
            return
        if e.kind == "ref":
            e2, p2, names = self.deref(e, path)
            if e2 is None:
                return
            self.stack.extend(names)
            if len(self.stack) > self.lim["depth"]:
                self.err("too_deep", p2, e2, f"nesting is deeper than {self.lim['depth']}", "flatten it")
            else:
                self.check_expr(e2, ty, p2, ctx)
            del self.stack[-len(names):]
            return
        if e.kind in ("op", "not", "ternary") and ty != "cond":
            if e.kind == "ternary":
                self.err("operator_not_allowed", path, e, "'? :' is not in blocks/1",
                         "use two components with when:, or a tone map {value: tone}")
            else:
                op = e.op if e.kind == "op" else "!"
                fix = ("put computed values (totals, counts) in the handler's snapshot and read them with "
                       "data.*" if op in "+-*/%" else "conditions go only in when:")
                self.err("operator_not_allowed", path, e, f"operator '{op}' is only allowed in when:", fix)
            return
        m = getattr(self, "t_" + ty.split(":")[0], None)
        if m is None:
            raise RuntimeError("no type " + ty)
        m(e, ty, path, ctx)

    def type_name(self, e):
        return {"lit": {"str": "a string", "raw": "a string", "num": "a number", "bool": "true/false",
                        "null": "null"}.get(getattr(e, "lt", ""), "a literal"),
                "list": "a list", "map": "a map", "comp": f"a {getattr(e, 'name', '')} component",
                "fn": f"{getattr(e, 'name', '')}(...)", "path": "a data path", "ref": "a reference"}.get(e.kind, e.kind)

    def wrong(self, e, path, want, fix=""):
        self.err("wrong_type", path, e, f"expected {want}, found {self.type_name(e)}", fix)

    # -- component slots
    def t_children_item(self, e, ty, path, ctx):
        if e.kind != "comp":
            self.wrong(e, path, "a component", "lists of children hold components like Text(...) or names of them")
            return
        self.check_comp(e, path, ctx)

    def t_children(self, e, ty, path, ctx, only=None, cap=None, what="children"):
        if e.kind == "ref":
            e2, p2, names = self.deref(e, path)
            if e2 is None:
                return
            self.stack.extend(names)
            self.t_children(e2, ty, p2, ctx, only, cap, what)
            del self.stack[-len(names):]
            return
        if e.kind != "list":
            if e.kind == "comp":
                self.wrong(e, path, "a list [ ... ]", f"wrap it: [{e.name}(...)]")
            else:
                self.wrong(e, path, "a list [ ... ] of components")
            return
        cap = cap or self.lim["children"]
        if len(e.items) > cap:
            self.err("too_many", path, e, f"{len(e.items)} items; limit {cap}", "")
        if not e.items and what in ("children", "columns", "fields", "tabs"):
            self.err("wrong_type", path, e, "the list is empty", "add at least one item")
        for i, it in enumerate(e.items):
            p = f"{path}/{i}"
            it2, p2, names = (it, p, []) if it.kind != "ref" else self.deref(it, p)
            if it2 is None:
                continue
            if only and not (it2.kind == "comp" and it2.name in only):
                want = " or ".join(only)
                self.err("not_allowed_here", p, it2,
                         f"{self.type_name(it2)} is not allowed here; expected {want}",
                         f"{what} hold only {want}")
                continue
            self.stack.extend(names)
            if len(self.stack) > self.lim["depth"]:
                self.err("too_deep", p2, it2, f"nesting is deeper than {self.lim['depth']}", "flatten it")
            elif it2.kind == "comp":
                self.check_comp(it2, p2 if names else p, ctx)
            else:
                self.check_expr(it2, "children_item", p2 if names else p, ctx)
            if names:
                del self.stack[-len(names):]

    def t_cols(self, e, ty, path, ctx):
        self.t_children(e, ty, path, ctx, only=["Col"], cap=MAX_COLS, what="columns")

    def t_tabs(self, e, ty, path, ctx):
        self.t_children(e, ty, path, ctx.with_(parent="Tabs"), only=["Tab"], cap=MAX_TABS, what="tabs")

    def t_fields(self, e, ty, path, ctx):
        self.t_children(e, ty, path, ctx.with_(in_form=True, parent="Form"), only=FIELD_COMPONENTS,
                        cap=MAX_FIELDS, what="fields")

    def t_buttons(self, e, ty, path, ctx):
        self.t_children(e, ty, path, ctx.with_(parent="TableActions"), only=["Button"],
                        cap=MAX_ROW_ACTIONS, what="row actions")

    def t_template(self, e, ty, path, ctx):
        if e.kind != "comp":
            self.wrong(e, path, "one component (the row template)")
            return
        self.check_comp(e, path, ctx)

    def t_cell(self, e, ty, path, ctx):
        if e.kind == "comp":
            if e.name not in CELL_COMPONENTS:
                self.err("not_allowed_here", path, e, f"{e.name} is not allowed in a table cell",
                         f"a cell is a value or one of {', '.join(CELL_COMPONENTS)}")
                return
            self.check_comp(e, path, ctx)
            return
        self.t_value(e, ty, path, ctx)

    # -- scalar slots
    def t_text(self, e, ty, path, ctx):
        if e.kind == "lit" and e.lt in ("str", "raw"):
            if len(e.value) > self.lim["string"]:
                self.err("too_many", path, e, f"string is {len(e.value)} characters; limit {self.lim['string']}", "")
            if e.lt == "str":
                self.check_interp(e, path, ctx)
            return
        if e.kind == "lit" and e.lt in ("num", "bool"):
            return
        if e.kind in ("path", "fn"):
            self.t_value(e, ty, path, ctx)
            return
        self.wrong(e, path, "text: a \"string\", a data path or a format call like money(...)")

    def t_string(self, e, ty, path, ctx):
        if e.kind == "lit" and e.lt in ("str", "raw"):
            return
        self.wrong(e, path, "a plain \"string\"")

    def t_html(self, e, ty, path, ctx):
        if not (e.kind == "lit" and e.lt in ("str", "raw")):
            self.wrong(e, path, "a string of HTML, best as \"\"\"...\"\"\"")
            return
        h = e.value
        self.html_bytes += len(h.encode())
        low = h.lower()
        bad = [(r"<script", "script is not allowed"), (r"\son[a-z]+\s*=", "event attributes (on...) are not allowed"),
               (r"javascript:", "javascript: links are not allowed"), (r"@import", "@import is not allowed"),
               (r"url\(\s*['\"]?(https?:)?//", "outside addresses are not allowed"),
               (r"<iframe|<object|<embed|<form", "this element is not allowed"),
               (r"data-vam-action", "actions are not allowed inside Html")]
        for pat, msg in bad:
            if re.search(pat, low):
                self.err("html_invalid", path, e, msg, "Html is static; use components for data and actions")
        if re.search(r"\{\s*(data|item)\.", h):
            self.warn("html_static", path, e, "Html does not fill {data.*}", "use Text or Stat for values")

    def t_name(self, e, ty, path, ctx):
        if not (e.kind == "lit" and e.lt == "str"):
            self.wrong(e, path, "a quoted name like \"add_expense\"")
            return
        if not NAME_RE.match(e.value):
            self.err("bad_name", path, e, f"'{e.value}' is not a valid name",
                     "use lower case letters, digits and _, starting with a letter (max 40)")

    def t_bool(self, e, ty, path, ctx):
        if not (e.kind == "lit" and e.lt == "bool"):
            self.wrong(e, path, "true or false")

    def t_boolv(self, e, ty, path, ctx):
        if e.kind == "path":
            t = self.resolve(e, path, ctx)
            if t is not None and stype(t) not in (None, "boolean"):
                self.err("wrong_type", path, e, f"{self.ptxt(e)} is {stype(t)}, expected boolean", "")
            return
        self.t_bool(e, ty, path, ctx)

    def t_int(self, e, ty, path, ctx):
        lo, hi = (int(x) for x in ty.split(":")[1].split("-"))
        if not (e.kind == "lit" and e.lt == "num" and isinstance(e.value, int)):
            self.wrong(e, path, f"a whole number {lo} to {hi}")
            return
        if not lo <= e.value <= hi:
            self.err("out_of_range", path, e, f"{e.value} is outside {lo} to {hi}", f"use {lo} to {hi}")

    def t_num(self, e, ty, path, ctx):
        if e.kind == "lit" and e.lt == "num":
            return
        if e.kind == "path":
            t = self.resolve(e, path, ctx)
            if t is not None and stype(t) is not None and not num_type(stype(t)):
                self.err("wrong_type", path, e, f"{self.ptxt(e)} is {stype(t)}, expected a number", "")
            return
        if e.kind == "fn":
            self.err("wrong_type", path, e, f"{e.name}(...) makes text; this prop needs a raw number",
                     f"pass the path without {e.name}(...)")
            return
        self.wrong(e, path, "a number or a data path to a number")

    def t_enum(self, e, ty, path, ctx):
        opts = ty.split(":", 1)[1].split("|")
        if not (e.kind == "lit" and e.lt == "str"):
            self.wrong(e, path, "one of " + ", ".join(f'"{o}"' for o in opts))
            return
        if e.value not in opts:
            hint = TOKEN_HINTS.get(e.value.lower())
            hint = hint if hint in opts else None
            near = hint or (nearest(e.value, opts, 1) or [None])[0]
            self.err("bad_token", path, e, f"\"{e.value}\" is not one of {', '.join(opts)}",
                     f"use \"{near}\"" if near else "")

    def t_tone(self, e, ty, path, ctx):
        self.t_enum(e, "enum:" + "|".join(TONES), path, ctx)

    def t_size(self, e, ty, path, ctx):
        self.t_enum(e, "enum:" + "|".join(SIZES), path, ctx)

    t_gap = t_size

    def t_tonemap(self, e, ty, path, ctx):
        if e.kind == "map":
            for k, v, l, c in e.pairs:
                self.t_tone(v, "tone", f"{path}/{k}", ctx)
            return
        self.t_tone(e, ty, path, ctx)

    def t_strlist(self, e, ty, path, ctx):
        if e.kind != "list":
            self.wrong(e, path, "a list of strings [\"a\", \"b\"]")
            return
        for i, it in enumerate(e.items):
            self.t_string(it, "string", f"{path}/{i}", ctx)

    def t_options(self, e, ty, path, ctx):
        if e.kind == "path":
            t = self.resolve(e, path, ctx)
            if t is not None and stype(t) not in (None, "array"):
                self.err("wrong_type", path, e, f"{self.ptxt(e)} is {stype(t)}, expected an array", "")
            elif t is not None and stype(t) == "array":
                it = t.get("items") or {}
                if stype(it) == "object":
                    props = it.get("properties", {})
                    if props and ("value" not in props or "label" not in props):
                        self.err("wrong_type", path, e, f"options objects need value and label fields; "
                                 f"{self.ptxt(e)} items have {', '.join(props)}",
                                 "make the handler send [{value, label}] or a list of strings")
            return
        if e.kind != "list":
            self.wrong(e, path, "a list of strings or a data path to one")
            return
        if not e.items:
            self.err("wrong_type", path, e, "options list is empty", "")
        for i, it in enumerate(e.items):
            if not (it.kind == "lit" and it.lt in ("str", "num")):
                self.wrong(it, f"{path}/{i}", "a string")

    def t_url(self, e, ty, path, ctx):
        if e.kind == "path":
            self.resolve(e, path, ctx)
            return
        if not (e.kind == "lit" and e.lt == "str"):
            self.wrong(e, path, "a \"https://...\" string or a data path")
            return
        if not re.match(r"^(https://|mailto:)", e.value):
            self.err("bad_url", path, e, f"'{e.value}' is not an https:// or mailto: address",
                     "use https:// (http and other schemes are refused)")

    def t_asset(self, e, ty, path, ctx):
        if not (e.kind == "lit" and e.lt == "str"):
            self.wrong(e, path, "a workspace file path string")
            return
        v = e.value
        if "://" in v or v.startswith("/") or ".." in v.split("/") or v.startswith("data:"):
            self.err("bad_asset", path, e, f"'{v}' is not a relative workspace path",
                     "save the image in the app folder and use a relative path like \"img/logo.png\"")

    def t_vmap(self, e, ty, path, ctx):
        if e.kind != "map":
            self.wrong(e, path, "a map {field: value}")
            return
        for k, v, l, c in e.pairs:
            if not NAME_RE.match(k):
                self.err("bad_name", f"{path}/{k}", v, f"'{k}' is not a valid field name", "")
            if v.kind == "lit" and v.lt in ("str", "num", "bool"):
                continue
            if v.kind == "path":
                self.resolve(v, f"{path}/{k}", ctx)
                continue
            self.wrong(v, f"{path}/{k}", "a literal or a data path (no format calls in values)")

    def t_series(self, e, ty, path, ctx):
        if e.kind == "list":
            if len(e.items) > MAX_SERIES:
                self.err("too_many", path, e, f"{len(e.items)} series; limit {MAX_SERIES}", "")
            for i, it in enumerate(e.items):
                self.t_fieldnum(it, "fieldnum", f"{path}/{i}", ctx)
            return
        self.t_fieldnum(e, "fieldnum", path, ctx)

    def t_field(self, e, ty, path, ctx, num=False):
        """Chart field: item.x, or the field name as a string, the same as Col("Label", "x")."""
        if e.kind == "lit" and e.lt == "str":
            node = ctx.item
            if node is None or not node.get("properties"):
                return
            props = node["properties"]
            if e.value not in props:
                opts = nearest(e.value, props)
                self.err("bad_path", path, e, f"rows have no field '{e.value}'",
                         (f"did you mean \"{opts[0]}\"? " if opts else "") + "fields: " + ", ".join(list(props)[:12]))
                return
            if num and not num_type(stype(props[e.value])):
                self.err("wrong_type", path, e, f"field '{e.value}' is {stype(props[e.value])}, expected a number", "")
            return
        if num:
            self.t_num(e, "num", path, ctx)
        else:
            self.t_value(e, "value", path, ctx)

    def t_fieldnum(self, e, ty, path, ctx):
        self.t_field(e, ty, path, ctx, num=True)

    def t_source(self, e, ty, path, ctx):
        if e.kind != "path":
            self.wrong(e, path, "a data path to a list, like data.rows")
            return
        if e.root == "item":
            self.err("nested_rows", path, e, "a list inside a row is not in blocks/1",
                     "flatten the rows in the snapshot")
            return
        t = self.resolve(e, path, ctx)
        if t is not None and stype(t) not in (None, "array"):
            self.err("wrong_type", path, e, f"{self.ptxt(e)} is {stype(t)}, expected a list (array)", "")

    def t_value(self, e, ty, path, ctx):
        if e.kind == "lit":
            if e.lt == "str":
                self.check_interp(e, path, ctx)
            return
        if e.kind == "path":
            t = self.resolve(e, path, ctx)
            if t is not None and stype(t) in ("object", "array"):
                self.err("wrong_type", path, e, f"{self.ptxt(e)} is {stype(t)}, expected a single value",
                         "point at a field inside it")
            return
        if e.kind == "fn":
            self.check_fn(e, path, ctx)
            return
        if e.kind == "comp":
            self.err("not_allowed_here", path, e, f"{e.name} is not allowed here; expected a value",
                     "use a data path, a string or a format call")
            return
        self.wrong(e, path, "a value: \"text\", a number, a data path or a format call")

    def t_cond(self, e, ty, path, ctx):
        if e.kind == "op":
            if e.op in ("&&", "||"):
                self.t_cond(e.a, ty, path, ctx)
                self.t_cond(e.b, ty, path, ctx)
                return
            if e.op in ("==", "!=", "<", ">", "<=", ">="):
                ts = []
                for side in (e.a, e.b):
                    if side.kind == "path":
                        ts.append(stype(self.resolve(side, path, ctx)))
                    elif side.kind == "lit":
                        ts.append({"num": "number", "str": "string", "bool": "boolean", "null": "null"}[side.lt])
                    else:
                        self.wrong(side, path, "a data path or a literal in a comparison")
                        return
                if e.op in ("<", ">", "<=", ">=") and any(t in ("string", "boolean") for t in ts):
                    self.err("wrong_type", path, e, f"'{e.op}' compares numbers", "")
                if None not in ts and "null" not in ts:
                    a, b = ("number" if num_type(ts[0]) else ts[0]), ("number" if num_type(ts[1]) else ts[1])
                    if a != b:
                        self.err("wrong_type", path, e, f"compares {ts[0]} with {ts[1]}", "")
                return
            self.err("operator_not_allowed", path, e, f"operator '{e.op}' is not allowed",
                     "put computed values in the snapshot")
            return
        if e.kind == "not":
            self.t_cond(e.a, ty, path, ctx)
            return
        if e.kind == "path":
            self.resolve(e, path, ctx)
            return
        if e.kind == "lit" and e.lt == "bool":
            return
        self.wrong(e, path, "a condition like item.status == \"open\"")

    # -- format calls and interpolation
    def check_fn(self, e, path, ctx):
        f = FORMATS.get(e.name)
        if f is None:
            opts = nearest(e.name, FORMATS) or list(FORMATS)
            self.err("unknown_function", path, e, f"no format '{e.name}'",
                     f"formats are {', '.join(FORMATS)}" + (f"; did you mean {opts[0]}?" if len(opts) < 4 else ""))
            return
        if e.named:
            self.err("wrong_type", path, e, f"{e.name}() takes positional arguments only", f.get("doc", ""))
        if not e.pos or len(e.pos) > 1 + len(f["args"]):
            self.err("wrong_type", path, e, f"wrong number of arguments to {e.name}()", f["doc"])
            return
        a0 = e.pos[0]
        if a0.kind == "path":
            t = self.resolve(a0, path, ctx)
            st = stype(t) if t is not None else None
            if st is not None:
                if f["first"] == "number" and not num_type(st):
                    self.err("wrong_type", path, a0, f"{e.name}() needs a number; {self.ptxt(a0)} is {st}", "")
                if f["first"] == "string" and st != "string":
                    self.err("wrong_type", path, a0, f"{e.name}() needs a date string; {self.ptxt(a0)} is {st}", "")
        elif a0.kind == "lit" and ((f["first"] == "number" and a0.lt == "num") or
                                   (f["first"] == "string" and a0.lt == "str")):
            pass
        else:
            self.wrong(a0, path, f"a data path as the first argument of {e.name}()")
        for i, a in enumerate(e.pos[1:]):
            at = f["args"][i]
            if at == "string":
                if not (a.kind == "lit" and a.lt == "str" and re.match(r"^[A-Z]{3}$", a.value)):
                    self.err("wrong_type", path, a, "currency is a 3-letter code like \"EUR\"", "")
            else:
                self.t_int(a, at, path, ctx)

    def check_interp(self, e, path, ctx):
        s = e.value
        if "{" not in s and "}" not in s:
            return
        i = 0
        while i < len(s):
            c = s[i]
            if s.startswith("{{", i) or s.startswith("}}", i):
                i += 2
                continue
            if c == "}":
                self.err("bad_string", path, e, "unmatched '}' in a string", "write }} for a literal brace")
                return
            if c == "{":
                j = s.find("}", i)
                if j < 0:
                    self.err("bad_string", path, e, "unmatched '{' in a string", "write {{ for a literal brace")
                    return
                inner = s[i + 1:j]
                try:
                    p = Parser(lex(inner))
                    x = p.expr()
                    if p.peek().kind != "NL":
                        raise ParseError("syntax", 0, 0, "extra text", "")
                except ParseError:
                    self.err("bad_string", path, e, f"'{{{inner}}}' is not a data path or format call",
                             "inside a string use {data.x} or {money(data.x)}; write {{ for a literal brace")
                    i = j + 1
                    continue
                x.line, x.col = e.line, e.col
                if x.kind == "path":
                    self.t_value(x, "value", path, ctx)
                elif x.kind == "fn":
                    x.pos = [setattr(a, "line", e.line) or setattr(a, "col", e.col) or a for a in x.pos]
                    self.check_fn(x, path, ctx)
                else:
                    self.err("bad_string", path, e, f"'{{{inner}}}' is not a data path or format call",
                             "inside a string use {data.x} or {money(data.x)}")
                i = j + 1
                continue
            i += 1

    # -- data paths
    def ptxt(self, e):
        return ".".join([e.root] + e.parts)

    def resolve(self, e, path, ctx):
        """Return the schema node for a path, {} when unknown, or None after an error."""
        if e.root == "item":
            if ctx.item is None:
                self.err("item_outside_rows", path, e, f"{self.ptxt(e)} is used outside a Table, List or chart",
                         "item.* works only inside the row template, columns, row actions or chart fields")
                return None
            node, label = ctx.item, f"rows of {ctx.item_src}"
        else:
            if not e.parts:
                self.err("bad_path", path, e, "'data' alone is not a value", "name a field: data.total")
                return None
            if self.schema is None:
                return {}
            node, label = self.schema, "data"
        walked = [e.root]
        for part in e.parts:
            if not node or stype(node) is None and "properties" not in node:
                return {}
            if stype(node) == "array":
                self.err("bad_path", path, e, f"{'.'.join(walked)} is a list; it has no field '{part}'",
                         "use a Table, List or chart to show rows")
                return None
            props = node.get("properties")
            if props is None:
                return {}
            if part not in props:
                opts = nearest(part, props)
                fields = ", ".join(list(props)[:12])
                self.err("bad_path", path, e, f"{'.'.join(walked)} has no field '{part}'",
                         (f"did you mean {'.'.join(walked + [opts[0]])}? " if opts else "") + f"fields: {fields}")
                return None
            node = props[part]
            walked.append(part)
        return node

    # -- components
    def check_comp(self, e, path, ctx):
        name = e.name
        spec = CATALOG.get(name)
        if spec is None:
            opts = nearest(name, CATALOG)
            alias = {"Card": "Section", "Container": "Column", "Stack": "Column", "VStack": "Column",
                     "HStack": "Row", "Label": "Text", "Paragraph": "Text", "Title": "Heading",
                     "Metric": "Stat", "Kpi": "Stat", "KPI": "Stat", "TextField": "Input",
                     "TextInput": "Input", "TextArea": "Input", "Checkbox": "Toggle", "Switch": "Toggle",
                     "DatePicker": "Date", "Dropdown": "Select", "Chart": "BarChart", "Tag": "Badge",
                     "Pill": "Badge", "ProgressBar": "Progress", "Divider": "Column", "Column_": "Col",
                     "Each": "List", "Repeat": "List", "Field": "KeyValue", "Pair": "KeyValue",
                     "Anchor": "Link", "Img": "Image", "Action": "Button", "Spacer": "Column"}.get(name)
            sug = alias or (opts[0] if opts else None)
            self.err("unknown_component", path, e, f"no component '{name}'",
                     (f"use {sug}" if sug else "") + ("; " if sug else "") + "components: " + ", ".join(CATALOG))
            return
        self.nodes += 1
        # placement rules
        if name == "Col" and ctx.parent != "Table.columns":
            self.err("not_allowed_here", path, e, "Col is only allowed in Table columns", "")
        if name == "Tab" and ctx.parent != "Tabs":
            self.err("not_allowed_here", path, e, "Tab is only allowed inside Tabs([...])", "")
        if spec.get("field") and not ctx.in_form:
            self.err("not_allowed_here", path, e, f"{name} is only allowed in a Form's fields",
                     "wrap fields: Form(\"action\", [ ... ])")
        if name == "Button" and ctx.in_form:
            self.err("not_allowed_here", path, e, "a Button cannot be inside a Form",
                     "the Form has its own submit button (submit: \"Add\")")
        if name == "Page" and path != "/root":
            self.err("not_allowed_here", path, e, "Page is only allowed as root", "use Section")
        if name == "Form" and ctx.in_form:
            self.err("not_allowed_here", path, e, "a Form cannot be inside a Form", "")
        if name in ("Table", "List", "BarChart", "LineChart", "PieChart") and ctx.item is not None:
            self.err("nested_rows", path, e, f"{name} inside a row is not in blocks/1",
                     "flatten the data in the snapshot")
            return
        # bind arguments
        props = dict(spec["props"])
        allprops = dict(props)
        allprops.update({k: P(v) for k, v in COMMON.items() if spec.get("painted", True)})
        given = {}
        sig = self.signature(name)
        if (len(e.pos) == 1 and e.pos[0].kind == "list" and len(spec["pos"]) >= 2
                and spec["pos"][1] == "children"):
            # Section([...]) / Page([...]): the title is missing, the list is the children
            alt = " or Column([...]) for no title" if name in ("Section", "Tab") else ""
            self.err("missing_prop", path, e, f"{name} needs '{spec['pos'][0]}' before the children list",
                     f"write {name}(\"Title\", [...]){alt}")
            e = Node("comp", e.line, e.col, name=name, pos=[Node("lit", e.line, e.col, value="?", lt="str"), e.pos[0]],
                     named=e.named)
        for i, a in enumerate(e.pos):
            if i >= len(spec["pos"]):
                self.err("too_many_args", f"{path}", a,
                         f"{name} takes {len(spec['pos'])} positional argument(s), found {len(e.pos)}",
                         f"name the extra ones (key: value). Signature: {sig}")
                break
            given[spec["pos"][i]] = (a, a)
        for k, v, l, c in e.named:
            if k in given:
                self.err("duplicate_prop", f"{path}/{k}", v, f"'{k}' is given twice", f"Signature: {sig}")
                continue
            if k not in allprops:
                low = k.lower()
                if low in STYLE_PROPS or low.endswith("color") or low.endswith("colour"):
                    fix = ("no raw colours or CSS outside Html; use tone: " + "|".join(TONES)
                           if "tone" in allprops else f"{name} has no styling props; layout and colours come from the theme")
                elif low in ("format", "fmt", "type", "kind") and name in ("Col", "Stat", "Text", "KeyValue"):
                    fix = "format by wrapping the value: money(x), number(x), percent(x), date(x), datetime(x), ago(x)"
                elif low in ("onclick", "onpress", "onsubmit", "on_click", "href", "submit_action"):
                    fix = "actions use Button(label, \"action_name\") or Form(\"action_name\", [...])"
                else:
                    opts = nearest(k, allprops)
                    fix = (f"did you mean {opts[0]}? " if opts else "") + f"Signature: {sig}"
                self.err("unknown_prop", f"{path}/{k}", Node("x", l, c), f"{name} has no prop '{k}'", fix)
                continue
            given[k] = (v, Node("x", l, c))
        for pn, ps in props.items():
            if ps["required"] and pn not in given:
                self.err("missing_prop", path, e, f"{name} needs '{pn}'", f"Signature: {sig}")
        if "span" in given and ctx.parent != "Grid":
            self.err("not_allowed_here", f"{path}/span", given["span"][1], "span works only on a direct child of Grid", "")
        # extra rules
        if name in ("Page", "Section", "Tab") and "title" in given:
            pass
        sub = ctx.with_(parent=name)
        for pn, (v, at) in given.items():
            ps = allprops[pn]
            p = f"{path}/{pn}"
            t = ps["type"]
            if name in ("Table", "List") and pn in ("columns", "template", "actions"):
                continue  # checked below with item scope
            if name in ("BarChart", "LineChart", "PieChart") and pn not in ("rows",):
                continue
            if t == "children":
                self.t_children(v, t, p, sub.with_(parent=name))
            elif pn == "when":
                self.check_expr(v, "cond", p, ctx)
            else:
                self.check_expr(v, t, p, sub)
        # row scopes
        if name in ("Table", "List", "BarChart", "LineChart", "PieChart") and "rows" in given:
            src = given["rows"][0]
            src2 = src
            if src.kind == "ref":
                src2, _, _ = self.deref(src, path + "/rows")
            item_schema = {}
            src_name = "rows"
            if src2 is not None and src2.kind == "path" and src2.root == "data":
                t = self.resolve(src2, path + "/rows", ctx) if self.schema is not None else {}
                src_name = self.ptxt(src2)
                if t is None:
                    item_schema = {}
                elif stype(t) == "array":
                    item_schema = t.get("items") or {}
                    if not item_schema and self.schema is not None:
                        self.warn("unchecked", path + "/rows", src2,
                                  f"{src_name} has no item schema (empty list in the sample?); item.* not checked", "")
            rctx = ctx.with_(item=item_schema, item_src=src_name)
            for pn, (v, at) in given.items():
                p = f"{path}/{pn}"
                if pn == "columns":
                    self.t_children(v, "cols", p, rctx.with_(parent="Table.columns"), only=["Col"],
                                    cap=MAX_COLS, what="columns")
                elif pn == "actions":
                    self.t_children(v, "buttons", p, rctx.with_(parent="TableActions"), only=["Button"],
                                    cap=MAX_ROW_ACTIONS, what="row actions")
                elif pn == "template":
                    self.check_expr(v, "template", p, rctx.with_(parent="List"))
                elif name.endswith("Chart") and pn not in ("rows",):
                    t = allprops[pn]["type"]
                    if pn == "when":
                        self.check_expr(v, "cond", p, ctx)
                    else:
                        self.check_expr(v, t, p, rctx if pn in ("x", "y", "label", "value") else ctx)
        if name.endswith("Chart") and "names" in given and "y" in given:
            y = given["y"][0]
            n = len(y.items) if y.kind == "list" else 1
            nm = given["names"][0]
            if nm.kind == "list" and len(nm.items) != n:
                self.err("wrong_type", f"{path}/names", nm, f"{len(nm.items)} names for {n} series", "")
        # action binding
        if name in ("Form", "Button") and "action" in given:
            self.check_action(e, name, given, path, ctx)
        if name == "Html":
            pass

    def signature(self, name):
        spec = CATALOG[name]
        parts = list(spec["pos"])
        opt = [k for k, v in spec["props"].items() if k not in spec["pos"]]
        return f"{name}({', '.join(parts)}" + (", " + ", ".join(f"{k}:" for k in opt) if opt else "") + ")"

    def check_action(self, e, name, given, path, ctx):
        an = given["action"][0]
        if not (an.kind == "lit" and an.lt == "str"):
            return
        aname = an.value
        self.used_actions.add(aname)
        if self.manifest is None:
            return
        acts = self.manifest.get("actions") or {}
        if aname not in acts:
            opts = nearest(aname, acts)
            self.err("unknown_action", f"{path}/action", an, f"action '{aname}' is not in page.json",
                     (f"did you mean \"{opts[0]}\"? " if opts else "") +
                     (f"actions: {', '.join(acts)}" if acts else "add it to page.json actions"))
            return
        inp = (acts[aname] or {}).get("input") or {}
        sent = {}  # field -> (kind, node, extra)
        if name == "Form" and "fields" in given:
            fl = given["fields"][0]
            if fl.kind == "ref":
                fl, _, _ = self.deref(fl, path)
            for i, f in enumerate(getattr(fl, "items", []) if fl is not None else []):
                if f.kind == "ref":
                    f, _, _ = self.deref(f, path)
                if f is None or f.kind != "comp" or f.name not in FIELD_COMPONENTS:
                    continue
                nm = f.pos[0] if f.pos else next((v for k, v, l, c in f.named if k == "name"), None)
                if nm is None or nm.kind != "lit":
                    continue
                if nm.value in sent:
                    self.err("duplicate_field", f"{path}/fields/{i}/name", nm, f"field '{nm.value}' appears twice", "")
                sent[nm.value] = ("field", f, f"{path}/fields/{i}/name", nm)
        if "values" in given and given["values"][0].kind == "map":
            for k, v, l, c in given["values"][0].pairs:
                if k in sent:
                    self.err("duplicate_field", f"{path}/values/{k}", v, f"'{k}' is sent twice", "")
                sent[k] = ("value", v, f"{path}/values/{k}", v)
        for fname, (kind, node, p, at) in sent.items():
            spec = inp.get(fname)
            if spec is None:
                opts = nearest(fname, inp)
                self.err("field_not_in_action", p, at, f"action '{aname}' has no input '{fname}'",
                         (f"did you mean {opts[0]}? " if opts else "") +
                         (f"inputs: {', '.join(inp)}" if inp else "the action takes no input"))
                continue
            want = spec.get("type")
            got = None
            if kind == "field":
                got = {"Input": ["string"], "Number": ["number", "integer"], "Select": ["string", "number", "integer"],
                       "Date": ["date", "string"], "Toggle": ["boolean"]}[node.name]
                if want not in got:
                    self.err("field_type", p, at, f"{node.name} sends {got[0]} but input '{fname}' is {want}",
                             {"string": "use Input or Select", "number": "use Number", "integer": "use Number",
                              "boolean": "use Toggle", "date": "use Date"}.get(want, ""))
                if node.name == "Select" and spec.get("enum"):
                    opt = node.pos[2] if len(node.pos) > 2 else next((v for k, v, l, c in node.named if k == "options"), None)
                    if opt is not None and opt.kind == "list":
                        badv = [it.value for it in opt.items if it.kind == "lit" and it.value not in spec["enum"]]
                        if badv:
                            self.err("field_type", p, at, f"options {badv} are not allowed by input '{fname}'",
                                     f"use only: {', '.join(map(str, spec['enum']))}")
                if spec.get("required") and node.name != "Toggle":
                    req = next((v for k, v, l, c in node.named if k == "required"), None)
                    if not (req is not None and req.kind == "lit" and req.value is True):
                        self.warn("not_required", p, at, f"input '{fname}' is required by page.json",
                                  "add required: true")
            else:
                if node.kind == "lit":
                    lt = {"str": "string", "num": "number", "bool": "boolean"}.get(node.lt)
                    if lt == "number" and isinstance(node.value, int):
                        lt = "integer"
                    if want and lt and not (lt == want or (want == "number" and lt == "integer") or
                                            (want == "date" and lt == "string")):
                        self.err("field_type", p, at, f"value is {lt} but input '{fname}' is {want}", "")
                elif node.kind == "path":
                    t = self.resolve(node, p, ctx)
                    st = stype(t) if t else None
                    if want and st and not (st == want or (want == "number" and st == "integer") or
                                            (want == "date" and st == "string")):
                        self.err("field_type", p, at, f"{self.ptxt(node)} is {st} but input '{fname}' is {want}", "")
        for fname, spec in inp.items():
            if spec.get("required") and fname not in sent:
                how = (f"add a field named \"{fname}\" or values: {{{fname}: ...}}" if name == "Form"
                       else f"add values: {{{fname}: item.{fname}}}" if ctx.item is not None
                       else f"add values: {{{fname}: ...}}")
                self.err("missing_field", f"{path}/action", an,
                         f"action '{aname}' needs input '{fname}', which this {name} does not send", how)


# ---------------------------------------------------------------------------
# Edits: merge by statement name

def merge(base_src, patch_src):
    base = parse(base_src)
    patch = parse(patch_src)
    order = [s.name for s in base]
    table = {s.name: s for s in base}
    lines = base_src.splitlines()
    plines = patch_src.splitlines()

    def text_of(src_lines, stmts, idx):
        s = stmts[idx]
        end = stmts[idx + 1].line - 1 if idx + 1 < len(stmts) else len(src_lines)
        chunk = src_lines[s.line - 1:end]
        while chunk and (not chunk[-1].strip() or chunk[-1].lstrip().startswith("#")):
            chunk.pop()
        return "\n".join(chunk)

    texts = {s.name: text_of(lines, base, i) for i, s in enumerate(base)}
    deleted = []
    for i, s in enumerate(patch):
        if s.expr.kind == "null":
            if s.name in table:
                order.remove(s.name)
                del table[s.name]
                deleted.append(s.name)
            continue
        if s.name not in table:
            order.append(s.name)
        table[s.name] = s
        texts[s.name] = text_of(plines, patch, i)
    # drop statements root cannot reach
    reach, todo = set(), ["root"]

    def refs(e, out):
        if e is None:
            return
        if e.kind == "ref":
            out.append(e.name)
        for attr in ("pos", "items"):
            for x in getattr(e, attr, []) or []:
                refs(x, out)
        for x in getattr(e, "named", []) or []:
            refs(x[1], out)
        for x in getattr(e, "pairs", []) or []:
            refs(x[1], out)
        for attr in ("a", "b", "cond"):
            refs(getattr(e, attr, None), out)

    while todo:
        n = todo.pop()
        if n in reach or n not in table:
            continue
        reach.add(n)
        out = []
        refs(table[n].expr, out)
        todo.extend(out)
    dropped = [n for n in order if n not in reach] if "root" in table else []
    merged = "\n".join(texts[n] for n in order if n not in dropped) + "\n"
    return merged, deleted, dropped


# ---------------------------------------------------------------------------
# CLI

def catalog_markdown():
    out = []
    for name, spec in CATALOG.items():
        pos = spec["pos"]
        req = [f"{p}" for p in pos]
        opt = [f"{k}: {v['type']}" for k, v in spec["props"].items() if k not in pos]
        out.append(f"| `{name}` | {', '.join(req)} | {'; '.join(opt) or '-'} | {spec['doc']} |")
    return "\n".join(out)


def main(argv):
    args = {"file": None, "manifest": None, "schema": None, "data": None, "kind": "app",
            "patch": None, "json": False, "print_merged": False}
    it = iter(argv)
    for a in it:
        if a in ("--manifest", "--schema", "--data", "--kind", "--patch"):
            try:
                args[a[2:]] = next(it)
            except StopIteration:
                print(f"missing value for {a}", file=sys.stderr)
                return 2
        elif a == "--json":
            args["json"] = True
        elif a == "--print-merged":
            args["print_merged"] = True
        elif a == "--catalog":
            print(catalog_markdown())
            return 0
        elif a in ("-h", "--help"):
            print(__doc__)
            return 0
        elif a.startswith("--"):
            print(f"unknown option {a}", file=sys.stderr)
            return 2
        else:
            args["file"] = a
    if not args["file"] or args["kind"] not in LIMITS:
        print(__doc__, file=sys.stderr)
        return 2

    def load(p, js=False):
        try:
            with open(p, encoding="utf-8") as f:
                return json.load(f) if js else f.read()
        except (OSError, ValueError) as ex:
            print(f"cannot read {p}: {ex}", file=sys.stderr)
            sys.exit(2)

    src = load(args["file"])
    fname = args["file"].rsplit("/", 1)[-1]
    manifest = load(args["manifest"], True) if args["manifest"] else None
    schema = load(args["schema"], True) if args["schema"] else None
    if schema is None and args["data"]:
        schema = infer_schema(load(args["data"], True))
    diags = []
    if manifest is not None:
        fmt = manifest.get("format")
        if fmt not in (None, FORMAT_ID):
            diags.append(Diag("error", "unsupported_format", "/", 0, 0, f"page.json format '{fmt}' is not supported",
                              f"use \"{FORMAT_ID}\""))
    lim = LIMITS[args["kind"]]
    if len(src.encode()) > lim["bytes"]:
        diags.append(Diag("error", "too_many", "/", 0, 0, f"file is {len(src.encode())} bytes; the "
                          f"{args['kind']} limit is {lim['bytes']}", "simplify the page"))
    if args["patch"]:
        try:
            src, deleted, dropped = merge(src, load(args["patch"]))
        except ParseError as pe:
            diags.append(Diag("error", pe.code, "/", pe.line, pe.col, pe.message, pe.fix))
            return report(diags, fname, args)
        for n in deleted:
            diags.append(Diag("info", "deleted", f"/{n}", 0, 0, f"'{n}' deleted by the patch"))
        for n in dropped:
            diags.append(Diag("info", "dropped", f"/{n}", 0, 0, f"'{n}' dropped: root no longer reaches it"))
        if args["print_merged"]:
            print(src, end="")
    try:
        stmts = parse(src)
    except ParseError as pe:
        diags.append(Diag("error", pe.code, "/", pe.line, pe.col, pe.message, pe.fix))
        return report(diags, fname, args)
    ck = Checker(stmts, manifest, schema, args["kind"])
    diags.extend(ck.run())
    if schema is None:
        diags.append(Diag("warning", "unchecked", "/", 0, 0, "no --schema or --data given; data paths not checked"))
    if manifest is None and ck.used_actions:
        diags.append(Diag("warning", "unchecked", "/", 0, 0, "no --manifest given; actions not checked"))
    return report(diags, fname, args)


def report(diags, fname, args):
    order = {"error": 0, "warning": 1, "info": 2}
    diags.sort(key=lambda d: (order[d.sev], d.line, d.col))
    errors = sum(1 for d in diags if d.sev == "error")
    if len(diags) > MAX_REPORTED:
        extra = len(diags) - MAX_REPORTED
        diags = diags[:MAX_REPORTED] + [Diag("info", "more", "/", 0, 0, f"{extra} more not shown; fix these first")]
    if args["json"]:
        print(json.dumps({"ok": errors == 0, "format": FORMAT_ID,
                          "diagnostics": [d.as_json() for d in diags]}, indent=1))
    else:
        for d in diags:
            print(d.text(fname))
        warns = sum(1 for d in diags if d.sev == "warning")
        print(f"{'ok' if errors == 0 else 'failed'}: {errors} error(s), {warns} warning(s)")
    return 0 if errors == 0 else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
