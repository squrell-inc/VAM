import type { components } from "./generated/openapi.d.ts";

export type RunEvent = components["schemas"]["RunEvent"];
export type RunStatus = components["schemas"]["RunStatus"];
export type ApprovalRequest = components["schemas"]["ApprovalRequest"];

/** A Space of an App, as the App routes read it. */
export interface Space {
  spaceId: string;
  label?: string;
  /** The Space is exempt from idle expiry. */
  keep: boolean;
  /** Unix seconds when the reaper may delete the Space, or null (kept, or a run is live). */
  expiresAt: number | null;
  /** A run is live or parked on the Space, so it cannot be reaped now. */
  reapBlocked: boolean;
  [field: string]: unknown;
}

export interface SpaceHandle {
  /** True when this call made the Space; false when the ref already had one. */
  created: boolean;
  space: Space;
}

export interface RunHandle {
  /** The run's URN. */
  runId: string;
  state: string;
  /** Set when the message joined a live task in the Space instead of starting a new run. */
  steered: boolean;
}

export interface SpaceUsage {
  spaceId: string;
  runs: number;
  promptTokens: number;
  completionTokens: number;
  spendMicro: number;
  erased?: boolean;
}

export interface Usage {
  appId: string;
  spaces: SpaceUsage[];
}

export interface PendingApproval {
  /** The id to pass to `decide`. */
  requestId: string;
  runId: string;
  tool: string;
  message: string;
  requestedArgs: Record<string, unknown>;
}

export type Decision = "approve" | "reject";

export const TERMINAL_STATES: ReadonlySet<string> = new Set([
  "RUN_STATE_SUCCEEDED",
  "RUN_STATE_FAILED",
  "RUN_STATE_CANCELLED",
  "RUN_STATE_TIMED_OUT",
  "RUN_STATE_EXPIRED",
  "RUN_STATE_REJECTED",
]);
