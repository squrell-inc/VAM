/**
 * App switches: what an App's runs may do. The App's owner sets them (the ceiling); an App key
 * can only narrow them, for a whole client or for one run.
 */

/** `all` tools, only `read_only` ones, or a list of tool names. */
export type SurfaceTools = "all" | "read_only" | string[];
export type SurfaceShow = "markdown" | "cards" | "asks" | "pages";
export type SurfacePreset = "answer" | "assistant" | "agent";

/** The App's switches, as `GET /v1/apps/{id}/surface` returns them. */
export interface Surface {
  preset: SurfacePreset;
  ask_user: boolean;
  ask_person: boolean;
  approvals: "owner" | "deny";
  delegate: boolean;
  make: boolean;
  /** `read_write` leaves each save to the memory broker's own rules. */
  memory: "off" | "read" | "read_write";
  tools: SurfaceTools;
  show: SurfaceShow[];
}

/** A narrowing sent with a run: every switch optional; vamd refuses any wider value (400). */
export type SurfaceNarrowing = Partial<Omit<Surface, "preset">>;

/** The App's current switches and the record they came from. */
export interface SurfaceRecord {
  appId: string;
  surface: Surface;
  digest: string;
  seq: number;
  /** True when the owner never set them: the answer preset. */
  isDefault: boolean;
  setBy?: string;
  /** Unix seconds. */
  setAt?: number;
}

const MEMORY_RANK: Record<Surface["memory"], number> = { off: 0, read: 1, read_write: 2 };

function toolsRank(t: "all" | "read_only"): number {
  return t === "all" ? 0 : 1;
}

function defined(s: SurfaceNarrowing | undefined): SurfaceNarrowing | undefined {
  if (!s) return undefined;
  return Object.fromEntries(Object.entries(s).filter(([, v]) => v !== undefined)) as SurfaceNarrowing;
}

/**
 * Merges two narrowings; the narrower value wins per switch: off over on, deny over owner, off
 * over read, `read_only` or a list over `all`, and the intersection of tool lists and of
 * show values. A list against `read_only` throws: the SDK cannot tell which named tools only
 * read. `undefined` when neither sets anything.
 */
export function mergeSurface(
  first: SurfaceNarrowing | undefined,
  second: SurfaceNarrowing | undefined,
): SurfaceNarrowing | undefined {
  // A key set to `undefined` narrows nothing: it never drops the other side's value.
  const a = defined(first);
  const b = defined(second);
  if (!a || Object.keys(a).length === 0) return b && Object.keys(b).length > 0 ? { ...b } : undefined;
  if (!b || Object.keys(b).length === 0) return { ...a };
  const out: SurfaceNarrowing = { ...a, ...b };
  for (const k of ["ask_user", "ask_person", "delegate", "make"] as const) {
    if (a[k] !== undefined && b[k] !== undefined) out[k] = a[k] && b[k];
  }
  if (a.approvals !== undefined && b.approvals !== undefined) {
    out.approvals = a.approvals === "deny" || b.approvals === "deny" ? "deny" : "owner";
  }
  if (a.memory !== undefined && b.memory !== undefined) {
    out.memory = MEMORY_RANK[a.memory] <= MEMORY_RANK[b.memory] ? a.memory : b.memory;
  }
  if (a.tools !== undefined && b.tools !== undefined) {
    if (Array.isArray(a.tools) && Array.isArray(b.tools)) {
      const keep = new Set(b.tools);
      out.tools = a.tools.filter((t) => keep.has(t));
    } else if (Array.isArray(a.tools) || Array.isArray(b.tools)) {
      // A name list against `read_only`: the SDK cannot tell which named tools only read, so
      // it refuses rather than drop either restriction. `all` against a list keeps the list.
      const other = Array.isArray(a.tools) ? b.tools : a.tools;
      if (other === "read_only") {
        throw new Error("surface.tools: a tool list cannot be merged with read_only; pick one");
      }
      out.tools = Array.isArray(a.tools) ? a.tools : b.tools;
    } else {
      out.tools = toolsRank(a.tools) >= toolsRank(b.tools) ? a.tools : b.tools;
    }
  }
  if (a.show !== undefined && b.show !== undefined) {
    const keep = new Set(b.show);
    out.show = a.show.filter((s) => keep.has(s));
  }
  return out;
}
