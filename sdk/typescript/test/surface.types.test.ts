// Type test (AS-R34): checked by `tsc --noEmit`; the runtime test below only keeps the runner happy.
import { test } from "node:test";
import type { Surface, SurfaceNarrowing, SurfaceRecord } from "../src/index.ts";

const full: Surface = {
  preset: "assistant",
  ask_user: true,
  ask_person: false,
  approvals: "owner",
  delegate: false,
  make: false,
  memory: "read",
  tools: ["kb.search"],
  show: ["markdown", "cards", "asks"],
};
const narrow: SurfaceNarrowing = { delegate: false, tools: "read_only" };
const record: SurfaceRecord = { appId: "app_1", surface: full, digest: "sha256:x", seq: 1, isDefault: false, setBy: "u" };

// @ts-expect-error a preset is never sent with a run
const withPreset: SurfaceNarrowing = { preset: "agent" };
// @ts-expect-error approvals is owner or deny
const badApprovals: SurfaceNarrowing = { approvals: "maybe" };
// @ts-expect-error show values are markdown, cards, asks or pages
const badShow: SurfaceNarrowing = { show: ["streaming"] };

test("surface types compile", () => {
  void [full, narrow, record, withPreset, badApprovals, badShow];
});
