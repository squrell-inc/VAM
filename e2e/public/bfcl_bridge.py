#!/usr/bin/env python3
"""The BFCL bench bridge of the VAM baseline benchmark (BB2). Runner only, loopback only.

It serves one BFCL case's tools over MCP to the bench node (vamd maps
https://bench-bridge.invalid/mcp to it), records every call, runs multi-turn calls on BFCL's own
classes, and grades the case with BFCL's own checker. Standard library plus bfcl-eval 2026.3.23
(installed with --no-deps, see requirements-bfcl.txt).

    BFCL_BRIDGE_TOKEN=... python3 -I e2e/public/bfcl_bridge.py serve --port 8765 [--self-check]
    python3 -I e2e/public/bfcl_bridge.py mock-scripts --out DIR
    python3 -I e2e/public/bfcl_bridge.py self-check

Specs: spec/features/bench-baseline/2-bfcl-bridge-and-runner.md and 4-fair-scoring-and-token-pass.md.
"""

import argparse
import ast
import copy
import decimal
import importlib.util
import json
import keyword
import os
import re
import sys
import threading
import time
import types
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

BFCL_VERSION = "2026.3.23"
MODEL = "vam-bench"
LIVE_MODEL = "vam-bench-live"
TOOL_PREFIX = "bench__"
# VAM refuses an MCP tool that shadows a runtime builtin (vam-spec validation.rs
# reserved_builtin_tool_names). BFCL's GorillaFileSystem has `grep`, so a reserved name is
# listed as `<name>_tool` and recorded under its BFCL name again (class A, BB-R23).
RESERVED_BUILTINS = {
    "read_file", "write_file", "edit_file", "delete_file", "glob", "grep", "run",
    "todo_write", "load_skill", "view_page", "find_tools",
}
RESERVED_SUFFIX = "_tool"


def listed_name(bfcl_name):
    """The name the bridge lists a BFCL function under (dots become underscores)."""
    name = re.sub(r"\.", "_", bfcl_name)
    if vam_name(name) in RESERVED_BUILTINS:
        name += RESERVED_SUFFIX
    return name


def vam_name(name):
    """The tool segment vamd makes of a listed name: lowercase, other chars become `_`."""
    return re.sub(r"[^a-z0-9_]", "_", name.lower())


def bfcl_name(name):
    """A listed name back to the name BFCL's checker reads (dots stay underscores)."""
    if name.endswith(RESERVED_SUFFIX) and vam_name(name[: -len(RESERVED_SUFFIX)]) in RESERVED_BUILTINS:
        return name[: -len(RESERVED_SUFFIX)]
    return name


def int_args(value, schema):
    """JSON numbers reach the bridge as doubles (VAM carries tool arguments in a protobuf
    Struct), so 5 arrives as 5.0. Where the BFCL doc says integer, an integral float is
    given back as an int; nothing else changes (class A, BB-R23)."""
    if not isinstance(schema, dict):
        return value
    t = schema.get("type")
    if t == "integer" and isinstance(value, float) and value.is_integer():
        return int(value)
    if t in ("array", "tuple") and isinstance(value, list):
        return [int_args(v, schema.get("items")) for v in value]
    if t in ("dict", "object") and isinstance(value, dict):
        props = schema.get("properties") or {}
        return {k: int_args(v, props.get(k)) for k, v in value.items()}
    return value


SELF_CHECK_SECONDS = 60
# The answer of a single-turn bench tool (BB-R62): it says the call counts and that a retry is no use.
SINGLE_TURN_REPLY = {
    "ok": True,
    "note": "Call recorded. This test tool returns no data, and calling it again returns the same answer.",
}
# How long the answer to a single-turn call waits for the runner to stop the run (BB-R73).
HOLD_SECONDS = 20
# The question a mock multi_turn_miss_param case asks in its first turn (BB-R70).
MOCK_QUESTION = {"jig": "vam.question", "data": {"question": "Which value should I use?"}}
HERE = os.path.dirname(os.path.abspath(__file__))
DEFAULT_SLICE = os.path.join(HERE, "bfcl-slice.yaml")
MORE_FUNCTIONS_TEXT = "I have updated some more functions you can choose from. What about now?"

IRRELEVANCE = ("irrelevance", "live_irrelevance")
RELEVANCE = ("live_relevance",)

CLASS_DOC_FILES = {
    "GorillaFileSystem": "gorilla_file_system.json",
    "MathAPI": "math_api.json",
    "MessageAPI": "message_api.json",
    "TwitterAPI": "posting_api.json",
    "TicketAPI": "ticket_api.json",
    "TradingBot": "trading_bot.json",
    "TravelAPI": "travel_booking.json",
    "VehicleControlAPI": "vehicle_control.json",
}


# ---- BFCL import: two stubs instead of packages we do not install ---------------------------

def _install_stubs():
    """`bfcl_eval.constants.model_config` imports every model handler (and their SDKs); the
    checker only reads `MODEL_CONFIG_MAPPING[name].underscore_to_dot`. `mpmath` is only used by
    MathAPI.logarithm; without it MathAPI does not import at all, so a small Decimal stand-in
    is put in place when the real package is missing (both the model's and the ground truth's
    calls run through the same stand-in)."""
    name = "bfcl_eval.constants.model_config"
    if name not in sys.modules:
        mod = types.ModuleType(name)

        class _Config:
            underscore_to_dot = True
            is_fc_model = True

        mod.MODEL_CONFIG_MAPPING = {MODEL: _Config()}
        sys.modules[name] = mod
    if "mpmath" not in sys.modules and importlib.util.find_spec("mpmath") is None:
        mp = types.ModuleType("mpmath")

        class _Mp:
            dps = 15

        def log(x):
            with decimal.localcontext() as c:
                c.prec = max(int(_Mp.dps), 1) + 5
                return +decimal.Decimal(repr(float(x))).ln()

        mp.mp = _Mp
        mp.log = log
        sys.modules["mpmath"] = mp


_install_stubs()
from bfcl_eval.constants.enums import Language  # noqa: E402
from bfcl_eval.constants.type_mappings import GORILLA_TO_OPENAPI  # noqa: E402
from bfcl_eval.eval_checker.ast_eval.ast_checker import ast_checker  # noqa: E402
from bfcl_eval.eval_checker.multi_turn_eval import multi_turn_utils  # noqa: E402
from bfcl_eval.eval_checker.multi_turn_eval.multi_turn_checker import (  # noqa: E402
    multi_turn_checker,
)


def bfcl_root():
    return list(importlib.util.find_spec("bfcl_eval").submodule_search_locations)[0]


def read_jsonl(path):
    with open(path, encoding="utf-8") as f:
        return [json.loads(line) for line in f if line.strip()]


# ---- Ported from bfcl_eval.model_handler.utils (that module needs tenacity, tree_sitter) ------

def _cast_to_openai_type(properties, mapping):
    for key, value in properties.items():
        if "type" not in value:
            properties[key]["type"] = "string"
        else:
            var_type = value["type"]
            if mapping == GORILLA_TO_OPENAPI and var_type == "float":
                properties[key]["format"] = "float"
                properties[key]["description"] += " This is a float type value."
            if var_type in mapping:
                properties[key]["type"] = mapping[var_type]
            else:
                properties[key]["type"] = "string"

        if properties[key]["type"] == "array" or properties[key]["type"] == "object":
            if "properties" in properties[key]:
                properties[key]["properties"] = _cast_to_openai_type(
                    properties[key]["properties"], mapping
                )
            elif "items" in properties[key]:
                properties[key]["items"]["type"] = mapping[properties[key]["items"]["type"]]
                if (
                    properties[key]["items"]["type"] == "array"
                    and "items" in properties[key]["items"]
                ):
                    properties[key]["items"]["items"]["type"] = mapping[
                        properties[key]["items"]["items"]["type"]
                    ]
                elif (
                    properties[key]["items"]["type"] == "object"
                    and "properties" in properties[key]["items"]
                ):
                    properties[key]["items"]["properties"] = _cast_to_openai_type(
                        properties[key]["items"]["properties"], mapping
                    )
    return properties


def mcp_tool(func_doc):
    """A BFCL function doc as an MCP tool, the way BFCL's OpenAI handler sends it."""
    item = copy.deepcopy(func_doc)
    params = item.get("parameters") or {"type": "dict", "properties": {}}
    params["type"] = "object"
    params["properties"] = _cast_to_openai_type(params.get("properties", {}), GORILLA_TO_OPENAPI)
    return {
        "name": listed_name(item["name"]),
        "description": item.get("description", ""),
        "inputSchema": params,
    }


# ---- The slice and the data ---------------------------------------------------------------

def load_slice(path):
    with open(path, encoding="utf-8") as f:
        text = f.read()
    head = {}
    for key in ("bfclVersion", "seed", "sliceVersion"):
        m = re.search(rf"^{key}: \"?([^\"\n]+)\"?$", text, re.M)
        head[key] = m.group(1) if m else None
    cases = re.findall(r"^  - \{ id: ([^,]+), category: ([a-z_]+) \}$", text, re.M)
    return head, [(i, c) for i, c in cases]


class Data:
    """The slice's BFCL entries and ground truth, loaded once."""

    def __init__(self, slice_path=DEFAULT_SLICE):
        self.head, self.cases = load_slice(slice_path)
        self.category = dict(self.cases)
        root = bfcl_root()
        self.entries = {}
        self.truth = {}
        self.class_docs = {}
        for cat in sorted(set(self.category.values())):
            entries = read_jsonl(os.path.join(root, "data", f"BFCL_v4_{cat}.json"))
            answers_path = os.path.join(root, "data", "possible_answer", f"BFCL_v4_{cat}.json")
            answers = read_jsonl(answers_path) if os.path.exists(answers_path) else []
            for i, e in enumerate(entries):
                if e["id"] in self.category:
                    self.entries[e["id"]] = e
                    # BFCL aligns prompts and answers by position, not by id.
                    if answers:
                        self.truth[e["id"]] = answers[i]["ground_truth"]
        for cls, f in CLASS_DOC_FILES.items():
            self.class_docs[cls] = read_jsonl(os.path.join(root, "data", "multi_turn_func_doc", f))

    def functions(self, case_id):
        """(base function docs, {turn: [added docs]}) of a case."""
        e = self.entries[case_id]
        if "involved_classes" not in e:
            return list(e["function"]), {}
        docs = [d for c in e["involved_classes"] for d in self.class_docs.get(c, [])]
        excluded = set(e.get("excluded_function") or [])
        missed = {int(k): list(v) for k, v in (e.get("missed_function") or {}).items()}
        held = {n for names in missed.values() for n in names}
        base = [d for d in docs if d["name"] not in excluded and d["name"] not in held]
        added = {t: [d for d in docs if d["name"] in names] for t, names in missed.items()}
        return base, added


def is_multi_turn(cat):
    return cat.startswith("multi_turn")


# ---- One case at a time -------------------------------------------------------------------

class HttpError(Exception):
    def __init__(self, status, body):
        super().__init__(body)
        self.status = status
        self.body = body


class Bridge:
    def __init__(self, data):
        self.data = data
        self.lock = threading.RLock()
        self.case = None
        self.loads = 0

    # -- control: case
    def load_case(self, case_id, turn):
        with self.lock:
            if turn == 0:
                if case_id not in self.data.entries:
                    raise HttpError(404, {"error": f"unknown case {case_id}"})
                base, added = self.data.functions(case_id)
                self._drop_globals("vam_bench_live_")
                self._release()
                self.loads += 1
                self.case = {
                    "id": case_id,
                    "category": self.data.category[case_id],
                    "entry": self.data.entries[case_id],
                    "docs": base,
                    "added": added,
                    "turn": 0,
                    "turns_seen": 1,
                    "calls": [],
                    "live_key": f"{case_id}_l{self.loads}",
                    "over": threading.Event(),
                }
                self.case["docs"] = base + added.get(0, [])
                return self._case_answer(True)
            c = self.case
            if c is None or c["id"] != case_id:
                raise HttpError(409, {"error": f"case {case_id} is not loaded"})
            if turn >= len(c["entry"]["question"]) or turn < 0:
                raise HttpError(400, {"error": f"case {case_id} has no turn {turn}"})
            new = c["added"].get(turn, [])
            c["docs"] = c["docs"] + new
            c["turn"] = turn
            c["turns_seen"] = max(c["turns_seen"], turn + 1)
            return self._case_answer(bool(new))

    def _case_answer(self, changed):
        c = self.case
        turns = [t[0]["content"] if t else "" for t in c["entry"]["question"]]
        return {"tools": self.tools(), "turns": turns, "toolsChanged": changed}

    def tools(self):
        return [mcp_tool(d) for d in self.case["docs"]] if self.case else []

    # -- MCP
    def mcp(self, req):
        """One JSON-RPC message; returns the response dict, or None for a notification."""
        method = req.get("method")
        rid = req.get("id")
        if rid is None:
            return None
        with self.lock:
            if self.case is None:
                return _rpc_error(rid, -32002, "no bench case is loaded")
            if method == "initialize":
                return _rpc(rid, {
                    "protocolVersion": (req.get("params") or {}).get("protocolVersion", "2025-06-18"),
                    "capabilities": {"tools": {"listChanged": False}},
                    "serverInfo": {"name": "bfcl-bench-bridge", "version": BFCL_VERSION},
                })
            if method == "tools/list":
                return _rpc(rid, {"tools": self.tools()})
            if method == "tools/call":
                p = req.get("params") or {}
                text = self.call(p.get("name", ""), p.get("arguments") or {})
                return _rpc(rid, {"content": [{"type": "text", "text": text}], "isError": False})
            if method == "ping":
                return _rpc(rid, {})
            return _rpc_error(rid, -32601, f"method {method} is not served")

    def hold(self, req):
        """Keeps the answer to a single-turn tool call back until the case is graded, so the runner
        can stop the run before the model is asked again (BB-R73). Never called under the lock."""
        with self.lock:
            c = self.case
        if req.get("method") == "tools/call" and c and not is_multi_turn(c["category"]):
            c["over"].wait(HOLD_SECONDS)

    def let_go(self, after_ms):
        """Lets a held answer go in `after_ms`: the runner asks for it just before it stops the run.
        vamd kills the guest first, then waits for its open calls."""
        with self.lock:
            if self.case is None:
                raise HttpError(409, {"error": "no bench case is loaded"})
            t = threading.Timer(after_ms / 1000, self.case["over"].set)
            t.daemon = True
            t.start()
        return {"ok": True}

    def _release(self):
        if self.case:
            self.case["over"].set()

    def call(self, name, args):
        c = self.case
        name = bfcl_name(name)
        doc = next((d for d in c["docs"] if re.sub(r"\.", "_", d["name"]) == name), None)
        args = _doc_args(doc, args)
        c["calls"].append({"name": name, "arguments": args, "turn": c["turn"]})
        if not is_multi_turn(c["category"]):
            return json.dumps(SINGLE_TURN_REPLY)
        # Only a listed function, with plain keyword names, is ever turned into Python call text
        # (vamd only offers listed tools, but the bridge does not rely on that).
        if doc is None or not isinstance(args, dict):
            return f"Error during execution: {name} is not a function of this case"
        bad = [k for k in args if not (isinstance(k, str) and k.isidentifier() and not keyword.iskeyword(k))]
        if bad:
            return f"Error during execution: argument names {bad!r} are not valid"
        e = c["entry"]
        call = f"{name}(" + ", ".join(f"{k}={v!r}" for k, v in args.items()) + ")"
        results, _ = multi_turn_utils.execute_multi_turn_func_call(
            func_call_list=[call],
            initial_config=e["initial_config"],
            involved_classes=e["involved_classes"],
            model_name=LIVE_MODEL,
            test_entry_id=c["live_key"],
            long_context=("long_context" in c["category"]),
        )
        return results[0]

    # -- grading
    def grade(self, reply="", first_step=None):
        """Grades the loaded case. `first_step` holds the bench calls of the model's first message
        with one, as the runner read them from the thread: `[{name, arguments}]`, the name without
        `bench__` and the arguments as the model's own JSON text (BB-R61)."""
        with self.lock:
            c = self.case
            if c is None:
                raise HttpError(409, {"error": "no bench case is loaded"})
            self._release()
            single = not is_multi_turn(c["category"])
            if single and not isinstance(first_step, list):
                raise HttpError(400, {"error": f"case {c['id']} is graded on its first step: send firstStep"})
            # A single-turn case is its first step alone: later calls count nowhere (BB-R60).
            calls = (self._first_step_calls(c, first_step) or []) if single else c["calls"]
            try:
                passed, err, expected = self._check(c, calls)
            except Exception as ex:  # the checker threw: a bench fault, never the model's
                raise HttpError(500, {"error": f"{type(ex).__name__}: {ex}"})
            return dict(
                {"pass": passed, "bfclError": None if passed else err,
                 "firstStepCalls": len(first_step) if single else None,
                 "calls": [dict(k) for k in calls],
                 "recordedCalls": len(c["calls"]),
                 "expected": expected},
                **facts(c, calls, expected),
            )

    @staticmethod
    def _first_step_calls(c, sent):
        """The first step's calls as recorded calls look (BFCL's names, integers as ints), or None
        when some arguments are not a JSON object (BFCL can't decode such a step)."""
        out = []
        for k in sent:
            # The model writes vamd's name of a tool; an unknown one keeps the name it wrote.
            name = str(k.get("name", ""))
            doc = next((d for d in c["docs"] if vam_name(listed_name(d["name"])) == name), None)
            try:
                args = json.loads(k.get("arguments"))
            except (TypeError, ValueError):
                return None
            if not isinstance(args, dict):
                return None
            name = re.sub(r"\.", "_", doc["name"]) if doc else bfcl_name(name)
            out.append({"name": name, "arguments": _doc_args(doc, args), "turn": 0})
        return out

    def _check_ast(self, c, calls):
        """BFCL's AST checker over `calls`: (valid, error type)."""
        if not calls:
            return False, "ast_decoder:decoder_failed"
        out = [{k["name"]: k["arguments"]} for k in calls]
        r = ast_checker(c["entry"]["function"], out, self.data.truth.get(c["id"]), Language.PYTHON,
                        c["category"], MODEL)
        return r["valid"], r.get("error_type")

    def _check(self, c, calls):
        cat = c["category"]
        truth = self.data.truth.get(c["id"])
        if cat in IRRELEVANCE:
            return (not calls), "irrelevance_error:decoder_success", []
        if cat in RELEVANCE:
            return bool(calls), "relevance_error:decoder_failed", []
        if not is_multi_turn(cat):
            return (*self._check_ast(c, calls), truth)
        if c["turns_seen"] != len(truth):
            return False, "multi_turn:force_terminated", truth
        decoded = [[] for _ in truth]
        for k in calls:
            s = f"{k['name']}(" + ",".join(f"{a}={v!r}" for a, v in k["arguments"].items()) + ")"
            decoded[k["turn"]].append([s])
        self._drop_globals("vam_bench_eval_", "vam_bench_ground_truth_eval_")
        entry = copy.deepcopy(c["entry"])
        r = multi_turn_checker(decoded, truth, entry, cat, MODEL)
        return r["valid"], r.get("error_type"), truth

    @staticmethod
    def _drop_globals(*prefixes):
        g = vars(multi_turn_utils)
        for k in [k for k in g if k.startswith(prefixes) and k.endswith("_instance")]:
            del g[k]


def _doc_args(doc, args):
    """Arguments with integral floats as ints where the function's doc says integer."""
    if doc is None or not isinstance(args, dict):
        return args
    return int_args(args, dict(doc.get("parameters") or {}, type="dict"))


def _rpc(rid, result):
    return {"jsonrpc": "2.0", "id": rid, "result": result}


def _rpc_error(rid, code, message):
    return {"jsonrpc": "2.0", "id": rid, "error": {"code": code, "message": message}}


def truth_names(c, expected):
    if is_multi_turn(c["category"]):
        return [[_call_name(s) for s in turn] for turn in expected]
    return [[re.sub(r"\.", "_", n) for d in expected for n in d]]


def _call_name(s):
    return s.split("(", 1)[0].strip()


def facts(c, calls, expected):
    """The tool-choice facts of design section 5."""
    cat = c["category"]
    names = [k["name"] for k in calls]
    if cat in IRRELEVANCE:
        return {"firstCallRight": False, "wrongTool": False, "noCall": not calls,
                "extraCalls": len(calls), "irrelevantCall": bool(calls)}
    if cat in RELEVANCE:
        return {"firstCallRight": bool(calls), "wrongTool": False, "noCall": not calls,
                "extraCalls": max(0, len(calls) - 1), "irrelevantCall": False}
    per_turn = truth_names(c, expected)
    want = {n for turn in per_turn for n in turn}
    total = sum(len(t) for t in per_turn)
    irrelevant = False
    if is_multi_turn(cat):
        empty = {i for i, t in enumerate(per_turn) if not t}
        irrelevant = any(k["turn"] in empty for k in calls)
    return {
        "firstCallRight": bool(names) and names[0] in want,
        "wrongTool": any(n not in want for n in names),
        "noCall": not calls,
        "extraCalls": max(0, len(calls) - total),
        "irrelevantCall": irrelevant,
    }


# ---- Ground-truth replay: self-check and mock scripts ---------------------------------------

def first_value(v):
    """A ground-truth value as one value: a dict's own values are lists of accepted values."""
    if isinstance(v, dict):
        out = {}
        for k, vals in v.items():
            if isinstance(vals, list) and vals:
                if vals[0] != "":
                    out[k] = first_value(vals[0])
            else:
                out[k] = vals
        return out
    return v


def first_args(answer, doc):
    """A single-turn ground-truth call {param: [accepted values]} as one argument set: the first
    accepted value of each parameter the function declares; `""` means "may be left out", sent
    as `""` only when the parameter is required."""
    params = (doc or {}).get("parameters") or {}
    props = params.get("properties", {})
    required = set(params.get("required", []))
    out = {}
    for k, values in answer.items():
        if k not in props or not values:
            continue
        if values[0] == "":
            if k in required:
                out[k] = ""
            continue
        out[k] = first_value(values[0])
    return out


def parse_call(s, docs):
    """A ground-truth call string `f(a, b=1)` as (name, args), positional args named from the doc."""
    node = ast.parse(s.strip(), mode="eval").body
    name = node.func.id if isinstance(node.func, ast.Name) else ast.unparse(node.func)
    args = {kw.arg: ast.literal_eval(kw.value) for kw in node.keywords}
    if node.args:
        doc = next((d for d in docs if d["name"] == name), None)
        order = list(((doc or {}).get("parameters") or {}).get("properties", {}))
        for i, a in enumerate(node.args):
            args[order[i]] = ast.literal_eval(a)
    return name, args


def placeholder(schema):
    t = (schema or {}).get("type")
    return {"integer": 0, "number": 0, "boolean": False, "array": [], "object": {}}.get(t, "")


def relevance_call(tool):
    props = tool["inputSchema"].get("properties", {})
    req = tool["inputSchema"].get("required", [])
    return tool["name"], {k: placeholder(props.get(k)) for k in req}


def replay_plan(data, case_id):
    """The ground truth as calls per turn: [[(name, args), ...], ...]."""
    cat = data.category[case_id]
    truth = data.truth.get(case_id)
    if cat in IRRELEVANCE:
        return [[]]
    if cat in RELEVANCE:
        base, _ = data.functions(case_id)
        return [[relevance_call(mcp_tool(base[0]))]]
    if not is_multi_turn(cat):
        docs = {d["name"]: d for d in data.entries[case_id]["function"]}
        return [[(re.sub(r"\.", "_", n), first_args(a, docs.get(n))) for d in truth for n, a in d.items()]]
    base, added = data.functions(case_id)
    docs = base + [d for v in added.values() for d in v]
    return [[parse_call(s, docs) for s in turn] for turn in truth]


def first_step_of(plan):
    """A plan's first turn as the runner sends a first step: vamd's names, arguments as JSON text."""
    return [{"name": vam_name(listed_name(n)), "arguments": json.dumps(a)} for n, a in plan[0]]


def self_check(data, bridge=None):
    """Replays every slice case's ground truth through the bridge; returns (passed, failures)."""
    bridge = bridge or Bridge(data)
    failures = []
    for case_id, _cat in data.cases:
        plan = replay_plan(data, case_id)
        for turn, calls in enumerate(plan):
            bridge.load_case(case_id, turn)
            for name, args in calls:
                bridge.call(listed_name(name), args)
        g = bridge.grade("", first_step_of(plan))
        if not g["pass"]:
            failures.append((case_id, g["bfclError"]))
    with bridge.lock:
        bridge.case = None
    return len(data.cases) - len(failures), failures


def mock_script(data, case_id):
    """The mock script of one case, or None when it can't be scripted (BB-R28)."""
    plan = replay_plan(data, case_id)
    cat = data.category[case_id]
    # BB-R70: a simple_python case would repeat its call after the first answer, but the runner
    # stops it first; a multi_turn_miss_param case ends its first turn with a question to the user.
    ask = cat == "multi_turn_miss_param" and len(plan) > 1
    rules = []
    for turn, calls in enumerate(plan):
        step = f"t{turn}"
        last = {"toolCall": {"name": "ask_user", "args": MOCK_QUESTION}} if ask and turn == 0 else None
        names = [TOOL_PREFIX + vam_name(listed_name(n)) for n, _ in calls]
        if not calls:
            rules.append({"when": {"step": step}, "reply": last or {"text": "No tool fits that request."}})
            continue
        tc = [{"name": TOOL_PREFIX + vam_name(listed_name(n)), "args": a} for n, a in calls]
        if not is_multi_turn(cat):
            first = {"toolCall": tc[0]}
            if len(tc) > 1:
                first["alsoToolCalls"] = tc[1:]
            rules.append({"when": {"step": step, "stepStart": True}, "reply": first})
            if cat == "simple_python":
                rules.append({"when": {"step": step, "toolName": names[0], "notAfterTool": names[0]},
                              "reply": first})
            rules.append({"when": {"step": step}, "reply": {"text": "Done."}})
            continue
        if len(set(names)) != len(names):
            return None
        rules.append({"when": {"step": step, "stepStart": True}, "reply": {"toolCall": tc[0]}})
        for prev, nxt in zip(names, tc[1:]):
            rules.append({"when": {"step": step, "toolName": prev}, "reply": {"toolCall": nxt}})
        rules.append({"when": {"step": step, "toolName": names[-1]}, "reply": last or {"text": "Done."}})
    return {"id": f"bfcl-{case_id}", "rules": rules}


def write_mock_scripts(data, out):
    os.makedirs(out, exist_ok=True)
    written = []
    for case_id, _cat in data.cases:
        s = mock_script(data, case_id)
        if s is None:
            continue
        with open(os.path.join(out, f"{s['id']}.json"), "w", encoding="utf-8") as f:
            json.dump(s, f, indent=2)
        written.append(case_id)
    return written


# ---- HTTP -------------------------------------------------------------------------------------

def make_handler(bridge, token):
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *_a):  # never log requests (the bearer rides in them)
            pass

        def _send(self, status, body=None, extra=None):
            raw = b"" if body is None else json.dumps(body).encode()
            self.send_response(status)
            if body is not None:
                self.send_header("Content-Type", "application/json")
            for k, v in (extra or {}).items():
                self.send_header(k, v)
            self.send_header("Content-Length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)

        def _body(self):
            n = int(self.headers.get("Content-Length") or 0)
            raw = self.rfile.read(n) if n else b""
            return json.loads(raw or b"{}")

        def _authed(self):
            return token and self.headers.get("Authorization") == f"Bearer {token}"

        def do_GET(self):
            if self.path == "/control/health":
                if not self._authed():
                    return self._send(401, {"error": "bearer required"})
                return self._send(200, {"ok": True, "bfclVersion": BFCL_VERSION,
                                        "sliceVersion": bridge.data.head.get("sliceVersion")})
            self._send(405 if self.path == "/mcp" else 404, {"error": "not served"})

        def do_DELETE(self):
            self._send(405 if self.path == "/mcp" else 404, {"error": "not served"})

        def do_POST(self):
            try:
                if self.path == "/mcp":
                    req = self._body()
                    if isinstance(req, list):
                        out = [r for r in (bridge.mcp(x) for x in req) if r is not None]
                        return self._send(200, out) if out else self._send(202)
                    r = bridge.mcp(req)
                    bridge.hold(req)
                    if r is None:
                        return self._send(202)
                    return self._send(200, r, {"Mcp-Session-Id": "bfcl-bench"})
                if not self.path.startswith("/control/"):
                    return self._send(404, {"error": "not served"})
                if not self._authed():
                    return self._send(401, {"error": "bearer required"})
                body = self._body()
                if self.path == "/control/case":
                    return self._send(200, bridge.load_case(str(body.get("id")), int(body.get("turn", 0))))
                if self.path == "/control/let-go":
                    return self._send(200, bridge.let_go(int(body.get("afterMs", 0))))
                if self.path == "/control/grade":
                    return self._send(200, bridge.grade(body.get("reply") or "", body.get("firstStep")))
                return self._send(404, {"error": "not served"})
            except HttpError as e:
                return self._send(e.status, e.body)
            except Exception as e:
                return self._send(500, {"error": f"{type(e).__name__}: {e}"})

    return Handler


def make_server(bridge, port, token):
    return ThreadingHTTPServer(("127.0.0.1", port), make_handler(bridge, token))


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("serve")
    s.add_argument("--port", type=int, required=True)
    s.add_argument("--slice", default=DEFAULT_SLICE)
    s.add_argument("--self-check", action="store_true")
    m = sub.add_parser("mock-scripts")
    m.add_argument("--out", required=True)
    m.add_argument("--slice", default=DEFAULT_SLICE)
    c = sub.add_parser("self-check")
    c.add_argument("--slice", default=DEFAULT_SLICE)
    a = ap.parse_args(argv)
    data = Data(a.slice)
    if a.cmd == "mock-scripts":
        written = write_mock_scripts(data, a.out)
        print(f"bfcl bridge: wrote {len(written)} mock scripts to {a.out}")
        return 0
    bridge = Bridge(data)
    if a.cmd == "self-check" or a.self_check:
        t = time.monotonic()
        ok, failures = self_check(data, bridge)
        took = time.monotonic() - t
        for case_id, err in failures:
            print(f"bfcl bridge: self-check failed on {case_id}: {err}", flush=True)
        if took > SELF_CHECK_SECONDS:
            print(f"bfcl bridge: self-check took {took:.0f} s (limit {SELF_CHECK_SECONDS} s)", flush=True)
        print(f"bfcl bridge: self-check {ok}/{len(data.cases)}", flush=True)
        if failures or took > SELF_CHECK_SECONDS:
            return 3
        if a.cmd == "self-check":
            return 0
    token = os.environ.get("BFCL_BRIDGE_TOKEN", "")
    if not token:
        print("bfcl bridge: BFCL_BRIDGE_TOKEN is not set", file=sys.stderr)
        return 2
    srv = make_server(bridge, a.port, token)
    print(f"bfcl bridge: listening on 127.0.0.1:{a.port}", flush=True)
    try:
        srv.serve_forever()
    except KeyboardInterrupt:
        pass
    return 0


if __name__ == "__main__":
    sys.exit(main())
