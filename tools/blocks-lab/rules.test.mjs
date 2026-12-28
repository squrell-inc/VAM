import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import { designProblems } from "./rules.mjs";
import { fill } from "./template.mjs";
test("the lab's own designs keep the rules", () => {
  for (const a of ["crm", "petty-cash"]) assert.deepEqual(designProblems(fs.readFileSync(new URL(`apps/${a}/design.css`, import.meta.url), "utf8")), []);
});
test("own colours, letters, sizes and outside files are refused", () => {
  for (const css of ["a{color:#fff}", "a{color:rgb(1 2 3)}", "a{font-family:Arial}", "a{font-size: 17px}", "a{border-radius: 9px}", "a{background:url(x)}", "a{position:fixed}", "@import 'x';", "a{top:0 !important}"])
    assert.equal(designProblems(css).length > 0, true, css);
});
test("values are escaped, and a missing field is named", () => {
  assert.equal(fill("{{#each data.r}}{{item.n}}{{/each}}", { r: [{ n: "<b>" }] }), "&#60;b&#62;");
  assert.throws(() => fill("{{data.x}}", {}), /no field data.x/);
});
test("motion is short and ends", () => {
  for (const css of ["a{animation: x 1s infinite}", "a{animation: x 3s}", "a{transition: all 12.5s}"]) assert.equal(designProblems(css).length > 0, true, css);
  assert.deepEqual(designProblems("a{animation: x 1.2s ease backwards; transition: transform .25s}"), []);
});
