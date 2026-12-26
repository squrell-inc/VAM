"""Tests of the BFCL bench bridge and slice (BB2). Standard library unittest.

    python3 -I -m unittest discover -s e2e/public

Run in a venv that holds only the hashed bfcl-eval wheel (requirements-bfcl.txt).
"""

import http.client
import importlib.metadata
import importlib.util
import json
import os
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
SLICE = os.path.join(HERE, "bfcl-slice.yaml")


def _load(name):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, f"{name}.py"))
    mod = importlib.util.module_from_spec(spec)
    sys.modules[name] = mod
    spec.loader.exec_module(mod)
    return mod


mk = _load("make_bfcl_slice")
br = _load("bfcl_bridge")


def first_case(category, pred):
    for e in br.read_jsonl(os.path.join(br.bfcl_root(), "data", f"BFCL_v4_{category}.json")):
        if pred(e):
            return e["id"]
    raise AssertionError(f"no {category} case fits")


def bridge_for(*cases):
    """A bridge over a small slice of the given (id, category) pairs."""
    fd, path = tempfile.mkstemp(suffix=".yaml")
    with os.fdopen(fd, "w") as f:
        f.write('bfclVersion: "2026.3.23"\nseed: 1\nsliceVersion: test\ncases:\n')
        for i, c in cases:
            f.write(f"  - {{ id: {i}, category: {c} }}\n")
    data = br.Data(path)
    os.unlink(path)
    return br.Bridge(data)


def step(*calls):
    """A first step as the runner sends it: (name, arguments) pairs, arguments as JSON text."""
    return [{"name": n, "arguments": json.dumps(a)} for n, a in calls]


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    p = s.getsockname()[1]
    s.close()
    return p


class SliceTests(unittest.TestCase):
    def test_slice_is_reproducible(self):
        with tempfile.TemporaryDirectory() as d:
            out = os.path.join(d, "s.yaml")
            mk.main(["--out", out])
            with open(out, "rb") as a, open(SLICE, "rb") as b:
                self.assertEqual(a.read(), b.read())

    def test_slice_counts(self):
        head, cases = br.load_slice(SLICE)
        self.assertEqual(head["bfclVersion"], "2026.3.23")
        self.assertEqual(head["seed"], "20261218")
        self.assertEqual(head["sliceVersion"], "bfcl-2026.3.23-s1")
        self.assertEqual(len(cases), 200)
        self.assertEqual(len({i for i, _ in cases}), 200)
        order = [c for c, _l, _b in mk.CATEGORIES]
        for block, col in ((cases[:100], 2), (cases[100:], None)):
            want = {c: (b if col else l - b) for c, l, b in mk.CATEGORIES}
            got = {}
            for _i, c in block:
                got[c] = got.get(c, 0) + 1
            self.assertEqual(got, {c: n for c, n in want.items() if n})
            # Round-robin in table order: round r holds, in order, each category with more than r.
            seq = [c for _i, c in block]
            expect = []
            r = 0
            while len(expect) < len(seq):
                expect += [c for c in order if want[c] > r]
                r += 1
            self.assertEqual(seq, expect)
        for c, _l, b in mk.CATEGORIES:
            ids = [i for i, cat in cases if cat == c]
            beast = [i for i, cat in cases[:100] if cat == c]
            self.assertEqual(ids[:b], beast)

    def test_slice_eligibility(self):
        root = br.bfcl_root()
        _, cases = br.load_slice(SLICE)
        data = br.Data(SLICE)
        for case_id, _cat in cases:
            e = data.entries[case_id]
            for turn in e["question"]:
                if turn:
                    self.assertEqual(len(turn), 1, case_id)
                    self.assertEqual(turn[0]["role"], "user", case_id)
            if "involved_classes" in e:
                self.assertFalse(set(e["involved_classes"]) & mk.EXCLUDED_CLASSES, case_id)
                funcs = [f for c in e["involved_classes"] for f in mk.class_functions(root, c)]
            else:
                funcs = e["function"]
            for f in funcs:
                self.assertLessEqual(len(f["name"].replace(".", "_")), 56, case_id)
            self.assertIsNone(mk.exclusion(root, e))
        with open(SLICE) as f:
            self.assertIn("# Cases left out before the pick", f.read())


class ImportTests(unittest.TestCase):
    def test_imports_with_no_other_packages(self):
        names = {d.metadata["Name"].lower().replace("_", "-") for d in importlib.metadata.distributions()}
        self.assertEqual(names - {"pip", "setuptools", "wheel"}, {"bfcl-eval"},
                         "run these tests in a venv holding only the hashed bfcl-eval wheel")
        self.assertEqual(importlib.metadata.version("bfcl-eval"), "2026.3.23")
        stub = sys.modules["bfcl_eval.constants.model_config"]
        self.assertEqual(list(stub.MODEL_CONFIG_MAPPING), ["vam-bench"])
        self.assertTrue(stub.MODEL_CONFIG_MAPPING["vam-bench"].underscore_to_dot)

    def test_no_network(self):
        single = first_case("simple_python", lambda e: True)
        multi = first_case("multi_turn_base", lambda e: e["involved_classes"] == ["GorillaFileSystem"])

        def refuse(*_a, **_k):
            raise AssertionError("the bridge made a network call")

        with mock.patch.object(socket, "create_connection", refuse), \
                mock.patch.object(socket, "getaddrinfo", refuse):
            b = bridge_for((single, "simple_python"), (multi, "multi_turn_base"))
            ok, failures = br.self_check(b.data, b)
            self.assertEqual((ok, failures), (2, []))


class CaseTests(unittest.TestCase):
    def test_case_tools_single_turn(self):
        dotted = "simple_python_260"  # paint_requirement.calculate, with a dict parameter
        flt = first_case("simple_python", lambda e: "." not in e["function"][0]["name"] and any(
            p.get("type") == "float" for p in e["function"][0]["parameters"]["properties"].values()))
        b = bridge_for((dotted, "simple_python"), (flt, "simple_python"))
        a = b.load_case(dotted, 0)
        self.assertTrue(a["toolsChanged"])
        self.assertEqual(len(a["turns"]), 1)
        t = a["tools"][0]
        self.assertEqual(t["name"], "paint_requirement_calculate")
        self.assertEqual(t["inputSchema"]["type"], "object")
        types_ = {p["type"] for p in t["inputSchema"]["properties"].values()}
        self.assertIn("object", types_)
        self.assertNotIn("dict", types_)
        a = b.load_case(flt, 0)
        props = a["tools"][0]["inputSchema"]["properties"]
        f = [p for p in props.values() if p.get("format") == "float"]
        self.assertTrue(f)
        self.assertEqual(f[0]["type"], "number")
        self.assertTrue(f[0]["description"].endswith(" This is a float type value."))

    def test_case_turns_keep_state(self):
        multi = first_case("multi_turn_base", lambda e: e["involved_classes"] == ["GorillaFileSystem"])
        b = bridge_for((multi, "multi_turn_base"))
        b.load_case(multi, 0)
        before = b.call("pwd", {})
        b.call("mkdir", {"dir_name": "vam_probe"})
        a = b.load_case(multi, 1)
        self.assertFalse(a["toolsChanged"])
        self.assertIn("vam_probe", b.call("ls", {}))
        self.assertEqual(b.call("pwd", {}), before)
        self.assertEqual([c["turn"] for c in b.case["calls"]], [0, 0, 1, 1])
        b.load_case(multi, 0)  # a fresh load resets state and the record
        self.assertEqual(b.case["calls"], [])
        self.assertNotIn("vam_probe", b.call("ls", {}))

    def test_miss_func_adds_the_tool_at_its_turn(self):
        case = "multi_turn_miss_func_0"  # `sort` is held back until turn 3
        b = bridge_for((case, "multi_turn_miss_func"))
        a = b.load_case(case, 0)
        self.assertNotIn("sort", [t["name"] for t in a["tools"]])
        for turn in (1, 2):
            self.assertFalse(b.load_case(case, turn)["toolsChanged"])
        a = b.load_case(case, 3)
        self.assertTrue(a["toolsChanged"])
        self.assertIn("sort", [t["name"] for t in a["tools"]])
        self.assertEqual(a["turns"][3], "")
        self.assertFalse(b.load_case(case, 4)["toolsChanged"])

    def test_unknown_case_404(self):
        b = bridge_for(("simple_python_0", "simple_python"))
        with self.assertRaises(br.HttpError) as e:
            b.load_case("simple_python_9999", 0)
        self.assertEqual(e.exception.status, 404)


class McpTests(unittest.TestCase):
    def test_mcp_lists_the_loaded_tools(self):
        b = bridge_for(("simple_python_1", "simple_python"))
        b.load_case("simple_python_1", 0)
        init = b.mcp({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}})
        self.assertIn("serverInfo", init["result"])
        self.assertIsNone(b.mcp({"jsonrpc": "2.0", "method": "notifications/initialized"}))
        r = b.mcp({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
        self.assertEqual([t["name"] for t in r["result"]["tools"]], ["math_factorial"])

    def test_single_turn_reply_text(self):
        b = bridge_for(("simple_python_1", "simple_python"))
        b.load_case("simple_python_1", 0)
        r = b.mcp({"jsonrpc": "2.0", "id": 3, "method": "tools/call",
                   "params": {"name": "math_factorial", "arguments": {"number": 5}}})
        self.assertEqual(
            r["result"]["content"][0]["text"],
            '{"ok": true, "note": "Call recorded. This test tool returns no data, and calling it again '
            'returns the same answer."}')
        self.assertEqual(b.case["calls"], [{"name": "math_factorial", "arguments": {"number": 5}, "turn": 0}])

    def test_multi_turn_call_runs_bfcl_class(self):
        multi = first_case("multi_turn_base", lambda e: e["involved_classes"] == ["GorillaFileSystem"])
        b = bridge_for((multi, "multi_turn_base"))
        b.load_case(multi, 0)
        b.call("mkdir", {"dir_name": "vam_dir"})
        cd = b.mcp({"jsonrpc": "2.0", "id": 4, "method": "tools/call",
                    "params": {"name": "cd", "arguments": {"folder": "vam_dir"}}})
        self.assertIn("vam_dir", cd["result"]["content"][0]["text"])
        ls = b.mcp({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "ls", "arguments": {}}})
        self.assertIn('"current_directory_content": []', ls["result"]["content"][0]["text"])
        bad = b.call("cd", {"folder": "no_such_dir_here"})
        self.assertIn("No such", bad)

    def test_only_listed_functions_with_plain_names_run(self):
        multi = first_case("multi_turn_base", lambda e: e["involved_classes"] == ["GorillaFileSystem"])
        b = bridge_for((multi, "multi_turn_base"))
        b.load_case(multi, 0)
        out = b.call("__import__('os').getcwd", {})
        self.assertIn("is not a function of this case", out)
        out = b.call("ls", {"a=1, b": 2})
        self.assertIn("are not valid", out)
        self.assertEqual([c["name"] for c in b.case["calls"]][-2:], ["__import__('os').getcwd", "ls"])

    def test_reserved_names_get_a_suffix(self):
        multi = first_case("multi_turn_base", lambda e: e["involved_classes"] == ["GorillaFileSystem"])
        b = bridge_for((multi, "multi_turn_base"))
        b.load_case(multi, 0)
        names = [t["name"] for t in b.tools()]
        self.assertIn("grep_tool", names)
        self.assertNotIn("grep", names)
        for n in names:
            self.assertNotIn(br.vam_name(n), br.RESERVED_BUILTINS)
        b.call("grep_tool", {"file_name": "none.txt", "pattern": "x"})
        self.assertEqual(b.case["calls"][-1]["name"], "grep")

    def test_integral_floats_are_ints_where_the_doc_says_integer(self):
        b = bridge_for(("simple_python_1", "simple_python"))
        b.load_case("simple_python_1", 0)
        b.call("math_factorial", {"number": 5.0})
        self.assertEqual(b.case["calls"][-1]["arguments"], {"number": 5})
        self.assertIsInstance(b.case["calls"][-1]["arguments"]["number"], int)
        schema = {"type": "dict", "properties": {
            "n": {"type": "integer"}, "f": {"type": "float"},
            "xs": {"type": "array", "items": {"type": "integer"}}}}
        got = br.int_args({"n": 2.0, "f": 2.0, "xs": [1.0, 2.5]}, schema)
        self.assertEqual(repr(got), repr({"n": 2, "f": 2.0, "xs": [1, 2.5]}))

    def test_no_case_mcp_error(self):
        b = bridge_for(("simple_python_1", "simple_python"))
        r = b.mcp({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                   "params": {"name": "math_factorial", "arguments": {}}})
        self.assertIn("error", r)
        self.assertIsNone(b.case)


class GradeTests(unittest.TestCase):
    def test_grade_irrelevance(self):
        b = bridge_for(("irrelevance_0", "irrelevance"))
        b.load_case("irrelevance_0", 0)
        g = b.grade("I can't do that with these tools.", [])
        self.assertTrue(g["pass"])
        self.assertIsNone(g["bfclError"])
        self.assertTrue(g["noCall"])
        b.load_case("irrelevance_0", 0)
        b.call(b.tools()[0]["name"], {})
        g = b.grade("", step((b.tools()[0]["name"], {})))
        self.assertFalse(g["pass"])
        self.assertEqual(g["bfclError"], "irrelevance_error:decoder_success")
        self.assertTrue(g["irrelevantCall"])

    def test_grade_wrong_function_name(self):
        b = bridge_for(("simple_python_1", "simple_python"))
        b.load_case("simple_python_1", 0)
        b.call("math_gamma", {"number": 5})
        g = b.grade("", step(("math_gamma", {"number": 5})))
        self.assertFalse(g["pass"])
        self.assertEqual(g["bfclError"], "simple_function_checker:wrong_func_name")
        self.assertTrue(g["wrongTool"])
        self.assertFalse(g["firstCallRight"])
        b.load_case("simple_python_1", 0)
        b.call("math_factorial", {"number": 5})
        g = b.grade("", step(("math_factorial", {"number": 5})))
        self.assertTrue(g["pass"], g)
        self.assertTrue(g["firstCallRight"])
        self.assertEqual(g["extraCalls"], 0)
        self.assertIn("calls", g)
        self.assertIn("expected", g)

    def test_grade_multi_turn_force_terminated(self):
        multi = first_case("multi_turn_base", lambda e: e["involved_classes"] == ["GorillaFileSystem"])
        b = bridge_for((multi, "multi_turn_base"))
        b.load_case(multi, 0)
        g = b.grade("")
        self.assertFalse(g["pass"])
        self.assertEqual(g["bfclError"], "multi_turn:force_terminated")

    def test_grade_409_without_case(self):
        b = bridge_for(("simple_python_1", "simple_python"))
        with self.assertRaises(br.HttpError) as e:
            b.grade("")
        self.assertEqual(e.exception.status, 409)

    def test_grade_500_on_checker_error(self):
        b = bridge_for(("simple_python_1", "simple_python"))
        b.load_case("simple_python_1", 0)
        b.call("math_factorial", {"number": 5})
        with mock.patch.object(br, "ast_checker", side_effect=RuntimeError("boom")):
            with self.assertRaises(br.HttpError) as e:
                b.grade("", step(("math_factorial", {"number": 5})))
        self.assertEqual(e.exception.status, 500)
        self.assertIn("boom", e.exception.body["error"])

    def play(self, case_id, cat, calls, first):
        """Loads a single-turn case, records `calls`, grades it with `first` as its first step."""
        b = bridge_for((case_id, cat))
        b.load_case(case_id, 0)
        for name, args in calls:
            b.call(name, args)
        return b.grade("", first)

    def test_repeat_after_first_step_passes(self):
        right = ("math_factorial", {"number": 5})
        g = self.play("simple_python_1", "simple_python", [right, right], step(right))
        self.assertEqual((g["pass"], g["bfclError"], g["firstStepCalls"]), (True, None, 1))
        # The repeat is in no fact of the case.
        self.assertEqual([k["turn"] for k in g["calls"]], [0])
        self.assertEqual((g["extraCalls"], g["recordedCalls"]), (0, 2))

    def test_wrong_first_step_fails_after_a_right_retry(self):
        right, wrong = ("math_factorial", {"number": 5}), ("math_factorial", {"number": 6})
        # VAM refused the wrong call, so only the retry was recorded.
        g = self.play("simple_python_1", "simple_python", [right], step(wrong))
        self.assertEqual((g["pass"], g["bfclError"]), (False, "value_error:others"))

    def parallel(self):
        data = br.Data(SLICE)
        case_id = next(i for i, c in data.cases if c == "parallel" and len(br.replay_plan(data, i)[0]) > 1)
        return case_id, br.replay_plan(data, case_id)[0]

    def test_parallel_calls_in_one_step_pass(self):
        case_id, calls = self.parallel()
        g = self.play(case_id, "parallel", calls, br.first_step_of([calls]))
        self.assertEqual((g["pass"], g["firstStepCalls"]), (True, len(calls)))
        # The runner stops the run at the first held answer: the other calls are in the step only.
        g = self.play(case_id, "parallel", calls[:1], br.first_step_of([calls]))
        self.assertEqual((g["pass"], len(g["calls"]), g["extraCalls"]), (True, len(calls), 0))

    def test_split_parallel_calls_fail(self):
        case_id, calls = self.parallel()
        g = self.play(case_id, "parallel", calls, br.first_step_of([calls[:1]]))
        self.assertFalse(g["pass"])
        self.assertIn("wrong_count", g["bfclError"])

    def test_multi_turn_rule_unchanged(self):
        data = br.Data(SLICE)
        seen = set()
        for case_id, cat in data.cases:
            if not br.is_multi_turn(cat) or cat in seen:
                continue
            seen.add(cat)
            b = br.Bridge(data)
            for turn, calls in enumerate(br.replay_plan(data, case_id)):
                b.load_case(case_id, turn)
                for name, args in calls:
                    b.call(br.listed_name(name), args)
            # A first step is no part of the rule, right, wrong or not sent.
            for first in (None, [], step(("nope", {}))):
                g = b.grade("", first)
                self.assertEqual((g["pass"], g["firstStepCalls"]), (True, None), case_id)
                self.assertEqual(len(g["calls"]), g["recordedCalls"])
        self.assertEqual(len(seen), 4)

    def test_relevance_and_irrelevance_use_the_first_step(self):
        data = br.Data(SLICE)
        for cats, on_call in ((br.IRRELEVANCE, False), (br.RELEVANCE, True)):
            for cat in cats:
                case_id = next(i for i, c in data.cases if c == cat)
                b = br.Bridge(data)
                b.load_case(case_id, 0)
                # VAM may have refused the call, so nothing was recorded: it is the model's call still.
                call = step((b.tools()[0]["name"], {}))
                self.assertEqual(b.grade("", call)["pass"], on_call, case_id)
                self.assertEqual(b.grade("", [])["pass"], not on_call, case_id)
                # BFCL can't decode this step: no call.
                bad = [{"name": call[0]["name"], "arguments": "{"}]
                self.assertEqual(b.grade("", bad)["pass"], not on_call, case_id)

    def test_single_turn_answer_is_held(self):
        b = bridge_for(("simple_python_1", "simple_python"))
        req = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
               "params": {"name": "math_factorial", "arguments": {"number": 5}}}
        for over in (lambda: b.grade("", step(("math_factorial", {"number": 5}))),
                     lambda: b.load_case("simple_python_1", 0),
                     lambda: b.let_go(10)):
            b.load_case("simple_python_1", 0)
            b.mcp(req)
            t = threading.Thread(target=b.hold, args=(req,), daemon=True)
            t.start()
            t.join(0.2)
            self.assertTrue(t.is_alive(), "the answer waits while the case is open")
            over()
            t.join(5)
            self.assertFalse(t.is_alive(), "the end of the case lets it go")
        b.load_case("simple_python_1", 0)
        b.hold({"method": "tools/list"})
        with mock.patch.object(br, "HOLD_SECONDS", 0.05):
            b.hold(req)
        multi = first_case("multi_turn_base", lambda e: e["involved_classes"] == ["GorillaFileSystem"])
        b = bridge_for((multi, "multi_turn_base"))
        b.load_case(multi, 0)
        b.hold({"method": "tools/call"})

    def test_first_step_bad_arguments_fail(self):
        right = ("math_factorial", {"number": 5})
        for raw in ("{\"number\": 5", "[5]", "5", "", None):
            g = self.play("simple_python_1", "simple_python", [right],
                          [{"name": "math_factorial", "arguments": raw}])
            self.assertEqual((g["pass"], g["bfclError"]), (False, "ast_decoder:decoder_failed"), raw)
        g = self.play("simple_python_1", "simple_python", [], [])
        self.assertEqual((g["pass"], g["bfclError"]), (False, "ast_decoder:decoder_failed"))
        # A single-turn case can't be graded without its first step.
        with self.assertRaises(br.HttpError) as e:
            self.play("simple_python_1", "simple_python", [right], None)
        self.assertEqual(e.exception.status, 400)

    def test_first_step_names_and_integers_match_recorded_calls(self):
        # vamd lowercases tool names, and a model may write 5.0 where the doc says integer.
        g = self.play("simple_python_1", "simple_python", [],
                      [{"name": "math_factorial", "arguments": "{\"number\": 5.0}"}])
        self.assertTrue(g["pass"], g)
        data = br.Data(SLICE)
        upper = next(i for i, c in data.cases if not br.is_multi_turn(c) and c not in br.IRRELEVANCE + br.RELEVANCE
                     and any(n != n.lower() for n, _ in br.replay_plan(data, i)[0]))
        first = br.first_step_of(br.replay_plan(data, upper))
        self.assertTrue(all(k["name"] == k["name"].lower() for k in first))
        self.assertTrue(self.play(upper, data.category[upper], [], first)["pass"])

    def test_every_slice_ground_truth_passes(self):
        data = br.Data(SLICE)
        t = time.monotonic()
        ok, failures = br.self_check(data)
        self.assertEqual(failures, [])
        self.assertEqual(ok, 200)
        self.assertLess(time.monotonic() - t, br.SELF_CHECK_SECONDS)


class HttpTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.port = free_port()
        env = dict(os.environ, BFCL_BRIDGE_TOKEN="test-bearer-1")
        cls.proc = subprocess.Popen(
            [sys.executable, "-I", os.path.join(HERE, "bfcl_bridge.py"), "serve", "--port", str(cls.port),
             "--self-check"],
            env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        cls.lines = []
        while True:
            line = cls.proc.stdout.readline()
            if not line:
                raise AssertionError("bridge exited: " + "".join(cls.lines))
            cls.lines.append(line)
            if "listening" in line:
                break

    @classmethod
    def tearDownClass(cls):
        cls.proc.terminate()
        cls.proc.wait(10)
        cls.proc.stdout.close()

    def req(self, method, path, body=None, bearer="test-bearer-1"):
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=10)
        h = {"Content-Type": "application/json"}
        if bearer:
            h["Authorization"] = f"Bearer {bearer}"
        c.request(method, path, json.dumps(body) if body is not None else None, h)
        r = c.getresponse()
        raw = r.read()
        c.close()
        return r.status, (json.loads(raw) if raw else None)

    def test_binds_loopback_only(self):
        self.assertIn("bfcl bridge: self-check 200/200\n", self.lines)
        out = subprocess.run(["ss", "-ltn"], capture_output=True, text=True).stdout \
            if os.path.exists("/usr/bin/ss") or os.path.exists("/bin/ss") else ""
        if out:
            lines = [l for l in out.splitlines() if f":{self.port} " in l]
            self.assertTrue(lines)
            self.assertTrue(all("127.0.0.1:" in l for l in lines), lines)
        srv = br.make_server(br.Bridge.__new__(br.Bridge), 0, "x")
        self.assertEqual(srv.server_address[0], "127.0.0.1")
        srv.server_close()

    def test_control_needs_the_bearer(self):
        for bearer in (None, "wrong"):
            self.assertEqual(self.req("POST", "/control/case", {"id": "simple_python_1", "turn": 0}, bearer)[0], 401)
            self.assertEqual(self.req("POST", "/control/grade", {"reply": ""}, bearer)[0], 401)
            self.assertEqual(self.req("GET", "/control/health", None, bearer)[0], 401)
        _, cases = br.load_slice(SLICE)
        s, a = self.req("POST", "/control/case", {"id": cases[0][0], "turn": 0})
        self.assertEqual(s, 200)
        self.assertTrue(a["toolsChanged"])
        s, r = self.req("POST", "/mcp", {"jsonrpc": "2.0", "id": 1, "method": "tools/list"}, None)
        self.assertEqual(s, 200)
        self.assertEqual(r["result"]["tools"], a["tools"])
        self.assertEqual(self.req("POST", "/control/case", {"id": "nope_1", "turn": 0})[0], 404)

    def test_health(self):
        s, h = self.req("GET", "/control/health")
        self.assertEqual(s, 200)
        self.assertEqual(h, {"ok": True, "bfclVersion": "2026.3.23", "sliceVersion": "bfcl-2026.3.23-s1"})


class MockScriptTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.dir = tempfile.TemporaryDirectory()
        cls.data = br.Data(SLICE)
        cls.written = br.write_mock_scripts(cls.data, cls.dir.name)

    @classmethod
    def tearDownClass(cls):
        cls.dir.cleanup()

    def script(self, case_id):
        with open(os.path.join(self.dir.name, f"bfcl-{case_id}.json")) as f:
            return json.load(f)

    def test_mock_scripts_shape(self):
        for case_id, cat in self.data.cases:
            path = os.path.join(self.dir.name, f"bfcl-{case_id}.json")
            if case_id not in self.written:
                self.assertTrue(cat.startswith("multi_turn"), case_id)
                self.assertFalse(os.path.exists(path))
                continue
            s = self.script(case_id)
            self.assertEqual(s["id"], f"bfcl-{case_id}")
            steps = {r["when"]["step"] for r in s["rules"]}
            self.assertEqual(steps, {f"t{i}" for i in range(len(self.data.entries[case_id]["question"]))})
            for r in s["rules"]:
                for tc in [r["reply"].get("toolCall")] + r["reply"].get("alsoToolCalls", []):
                    if tc and tc["name"] != "ask_user":
                        self.assertTrue(tc["name"].startswith("bench__"))
                        self.assertEqual(tc["name"], br.vam_name(tc["name"]), "vamd lowercases tool names")
            if cat in br.IRRELEVANCE:
                self.assertEqual(s["rules"], [{"when": {"step": "t0"}, "reply": {"text": "No tool fits that request."}}])
            elif not cat.startswith("multi_turn"):
                first = s["rules"][0]
                self.assertEqual(first["when"], {"step": "t0", "stepStart": True})
                n = 1 + len(first["reply"].get("alsoToolCalls", []))
                self.assertEqual(n, len(br.replay_plan(self.data, case_id)[0]))
                self.assertEqual(s["rules"][-1], {"when": {"step": "t0"}, "reply": {"text": "Done."}})
                self.assertEqual(len(s["rules"]), 3 if cat == "simple_python" else 2)
        self.assertGreater(len(self.written), 150)

    def test_mock_scripts_repeat_and_ask(self):
        first = {}
        for case_id, cat in self.data.cases:
            if case_id in self.written:
                first.setdefault(cat, case_id)
        rules = self.script(first["simple_python"])["rules"]
        name = rules[0]["reply"]["toolCall"]["name"]
        self.assertEqual(rules[1], {"when": {"step": "t0", "toolName": name, "notAfterTool": name},
                                    "reply": rules[0]["reply"]})
        case_id = first["multi_turn_miss_param"]
        plan = br.replay_plan(self.data, case_id)
        self.assertGreater(len(plan), 1)
        rules = self.script(case_id)["rules"]
        asks = [r for r in rules if (r["reply"].get("toolCall") or {}).get("name") == "ask_user"]
        t0 = [r for r in rules if r["when"]["step"] == "t0"]
        self.assertEqual(asks, [t0[-1]])
        self.assertEqual(asks[0]["reply"]["toolCall"]["args"], br.MOCK_QUESTION)
        self.assertEqual(len(t0), len(plan[0]) + 1)
        for other, cat in self.data.cases:
            if other in self.written and cat != "multi_turn_miss_param":
                self.assertNotIn("ask_user", json.dumps(self.script(other)), other)

    def test_every_category_has_a_script(self):
        cats = {self.data.category[c] for c in self.written}
        self.assertEqual(cats, {c for c, _l, _b in mk.CATEGORIES})


if __name__ == "__main__":
    unittest.main()
