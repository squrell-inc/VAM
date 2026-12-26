import { toError, VamError } from "./errors.ts";
import { refuseInBrowser } from "./guard.ts";
import { mergeSurface, type SurfaceNarrowing, type SurfaceRecord } from "./surface.ts";
import {
  TERMINAL_STATES,
  type ApprovalRequest,
  type Decision,
  type PendingApproval,
  type RunEvent,
  type RunHandle,
  type Space,
  type SpaceHandle,
  type Usage,
} from "./types.ts";

refuseInBrowser();

export interface ClientOptions {
  /** vamd's address, for example `https://vam.example.com`. */
  baseUrl: string;
  /** The App's key. Without `spaces:create` the client can read Spaces but not make them. */
  appKey: string;
  /** The App's id (`app_...`). */
  appId: string;
  /**
   * The App owner's token. Only `decide` and `pendingApprovals` use it: an App key cannot
   * answer an approval, because approvals go to the App owner.
   */
  ownerToken?: string;
  /** For tests and proxies; defaults to the global `fetch`. */
  fetch?: typeof fetch;
  /**
   * Switches narrowed for every run this client starts. They can only narrow what the App's
   * owner set; vamd refuses a wider value with 400.
   */
  surface?: SurfaceNarrowing;
}

export interface StartRunOptions {
  spaceId: string;
  prompt: string;
  /** Replaying the same key returns the same run. A fresh one is made when omitted. */
  idempotencyKey?: string;
  model?: string;
  /** Switches narrowed for this run only, merged with the client's: the narrower value wins. */
  surface?: SurfaceNarrowing;
}

export interface FollowOptions {
  /** Only events after this sequence number. */
  after?: number;
  /** Milliseconds between polls (default 500). */
  pollMs?: number;
  /** Stop following when aborted. */
  signal?: AbortSignal;
  /** Give up with an error after this long (default none). */
  timeoutMs?: number;
}

const enc = encodeURIComponent;

export class AppClient {
  readonly #base: string;
  readonly #appKey: string;
  readonly #appId: string;
  readonly #owner: string | undefined;
  readonly #fetch: typeof fetch;
  readonly #surface: SurfaceNarrowing | undefined;

  constructor(opts: ClientOptions) {
    if (!opts.baseUrl || !opts.appKey || !opts.appId) {
      throw new Error("createClient needs baseUrl, appKey and appId");
    }
    this.#base = opts.baseUrl.replace(/\/+$/, "");
    this.#appKey = opts.appKey;
    this.#appId = opts.appId;
    this.#owner = opts.ownerToken;
    this.#fetch = opts.fetch ?? globalThis.fetch.bind(globalThis);
    this.#surface = opts.surface ? { ...opts.surface } : undefined;
  }

  /** Never prints the key, whatever logs the client. */
  toJSON(): { appId: string } {
    return { appId: this.#appId };
  }

  async #call<T>(
    method: string,
    path: string,
    opts: { body?: unknown; bearer?: string; idempotencyKey?: string; signal?: AbortSignal } = {},
  ): Promise<{ status: number; data: T }> {
    const headers: Record<string, string> = {
      authorization: `Bearer ${opts.bearer ?? this.#appKey}`,
      accept: "application/json",
    };
    if (opts.body !== undefined) headers["content-type"] = "application/json";
    if (method !== "GET") headers["idempotency-key"] = opts.idempotencyKey ?? crypto.randomUUID();
    const init: RequestInit = { method, headers };
    if (opts.body !== undefined) init.body = JSON.stringify(opts.body);
    if (opts.signal) init.signal = opts.signal;
    const res = await this.#fetch(`${this.#base}${path}`, init);
    const text = await res.text();
    if (!res.ok) {
      const err = toError(res.status, text, res.headers.get("retry-after"));
      err.request = `${method} ${path.split("?")[0]}`;
      throw err;
    }
    return { status: res.status, data: (text ? JSON.parse(text) : {}) as T };
  }

  #appPath(suffix = ""): string {
    return `/v1/apps/${enc(this.#appId)}${suffix}`;
  }

  /** Get the Space for `ref`, making it on first use. The same ref always gives the same Space. */
  async space(ref: string, label?: string): Promise<SpaceHandle> {
    const body: Record<string, string> = { ref };
    if (label !== undefined) body["label"] = label;
    const { status, data } = await this.#call<Space>("POST", this.#appPath("/spaces"), { body });
    return { created: status === 201, space: data };
  }

  async getSpace(spaceId: string): Promise<Space> {
    return (await this.#call<Space>("GET", this.#appPath(`/spaces/${enc(spaceId)}`))).data;
  }

  async listSpaces(): Promise<Space[]> {
    const spaces: Space[] = [];
    let token = "";
    for (let page = 0; page < 1000; page++) {
      const path = this.#appPath(`/spaces?pageSize=200${token ? `&pageToken=${enc(token)}` : ""}`);
      const { data } = await this.#call<{ spaces?: Space[]; nextPageToken?: string }>("GET", path);
      spaces.push(...(data.spaces ?? []));
      token = data.nextPageToken ?? "";
      if (!token) break;
    }
    return spaces;
  }

  /** Exempt a Space from idle expiry (or remove the exemption). Needs `spaces:create`. */
  async keepSpace(spaceId: string, keep = true): Promise<Space> {
    return (await this.#call<Space>("PUT", this.#appPath(`/spaces/${enc(spaceId)}`), { body: { keep } })).data;
  }

  /**
   * Erase a Space and its workspace at once. Refused (409) while a run is live on it. When it has
   * apps with data, say what becomes of them: `keep` erases everything but those apps, `delete`
   * erases them too. Without a choice such a Space is refused with an `AppDataError`.
   */
  async deleteSpace(spaceId: string, opts: { appData?: "keep" | "delete" } = {}): Promise<void> {
    const choice = opts.appData === undefined ? "" : `?appData=${enc(opts.appData)}`;
    await this.#call("DELETE", this.#appPath(`/spaces/${enc(spaceId)}${choice}`));
  }

  /** Runs, tokens and spend per Space, from the run metering. */
  async usage(filter: { spaceId?: string; since?: number; until?: number } = {}): Promise<Usage> {
    const q = new URLSearchParams();
    if (filter.spaceId) q.set("spaceId", filter.spaceId);
    if (filter.since !== undefined) q.set("since", String(filter.since));
    if (filter.until !== undefined) q.set("until", String(filter.until));
    const qs = q.size > 0 ? `?${q.toString()}` : "";
    return (await this.#call<Usage>("GET", this.#appPath(`/usage${qs}`))).data;
  }

  /**
   * Start a run in a Space. The agent and version are the App's own pin; a Space with a live
   * task takes the message into that task (`steered: true`) instead of starting a new run.
   */
  async startRun(o: StartRunOptions): Promise<RunHandle> {
    const inputs: Record<string, unknown> = { prompt: o.prompt };
    if (o.model !== undefined) inputs["model"] = o.model;
    const surface = mergeSurface(this.#surface, o.surface);
    if (surface !== undefined) inputs["surface"] = surface;
    const key = o.idempotencyKey ?? crypto.randomUUID();
    const { status, data } = await this.#call<{
      status?: { runId?: { urn?: string }; state?: string };
      inbox?: { runId?: string };
    }>("POST", "/v1/runs", {
      idempotencyKey: key,
      body: { spec: { spaceId: o.spaceId, inputs, idempotencyKey: key } },
    });
    const runId = data.status?.runId?.urn ?? data.inbox?.runId;
    if (!runId) throw new VamError(status, "UNKNOWN", "vamd started a run but named no run id", false);
    return { runId, state: data.status?.state ?? "", steered: data.inbox !== undefined };
  }

  /** The App's switches: what its runs may do, as its owner set them (or the answer preset). */
  async surface(): Promise<SurfaceRecord> {
    return (await this.#call<SurfaceRecord>("GET", this.#appPath("/surface"))).data;
  }

  async getRun(runId: string, signal?: AbortSignal): Promise<{ runId: string; state: string }> {
    const { data } = await this.#call<{ status?: { state?: string } }>("GET", `/v1/runs/${enc(runId)}`, signal ? { signal } : {});
    return { runId, state: data.status?.state ?? "" };
  }

  /**
   * Read a run's events in order until the run ends and every event is delivered. Polls
   * `/v1/runs/{id}/events?after=`; never repeats an event.
   */
  async *follow(runId: string, o: FollowOptions = {}): AsyncGenerator<RunEvent, void, void> {
    let after = o.after ?? 0;
    const pollMs = o.pollMs ?? 500;
    const deadline = o.timeoutMs === undefined ? Infinity : Date.now() + o.timeoutMs;
    for (;;) {
      if (o.signal?.aborted) return;
      // Every request is bounded by the abort signal and by what is left of `timeoutMs`.
      const signals: AbortSignal[] = [];
      if (o.signal) signals.push(o.signal);
      const timer = deadline === Infinity ? undefined : AbortSignal.timeout(Math.max(1, deadline - Date.now()));
      if (timer) signals.push(timer);
      const signal = signals.length > 0 ? AbortSignal.any(signals) : undefined;
      let state: string;
      let events: RunEvent[];
      try {
        // Read the state first: events written after this read are fetched on the next pass.
        state = (await this.getRun(runId, signal)).state;
        const { data } = await this.#call<{ events?: RunEvent[] }>(
          "GET",
          `/v1/runs/${enc(runId)}/events?after=${after}`,
          signal ? { signal } : {},
        );
        events = data.events ?? [];
      } catch (e) {
        if (o.signal?.aborted) return;
        // The timer can fire a millisecond before Date.now() reaches the deadline, so ask the signal too.
        if (timer?.aborted || Date.now() >= deadline) throw new Error(`follow timed out after ${o.timeoutMs} ms`);
        throw e;
      }
      for (const ev of events) {
        const seq = Number(ev.sequence ?? 0);
        if (seq > after) {
          after = seq;
          yield ev;
        }
      }
      // The events were read after the terminal state, so none is missed.
      if (TERMINAL_STATES.has(state)) return;
      if (Date.now() >= deadline) throw new Error(`follow timed out after ${o.timeoutMs} ms`);
      await sleep(pollMs, o.signal);
    }
  }

  /**
   * Follow a run to its end. Returns its final state and, when it finished, the agent's final
   * `answer` (from the run's `run.completed` event).
   */
  async wait(runId: string, o: FollowOptions = {}): Promise<{ state: string; answer: string | undefined }> {
    let answer: string | undefined;
    for await (const ev of this.follow(runId, o)) {
      if (ev.eventType?.endsWith("run.completed")) answer = answerOf(ev.payload);
    }
    return { state: (await this.getRun(runId)).state, answer };
  }

  /** Approvals waiting on a run. Needs `ownerToken`. */
  async pendingApprovals(runId: string): Promise<PendingApproval[]> {
    type Claims = NonNullable<ApprovalRequest["claims"]> & { kind?: string };
    const found: PendingApproval[] = [];
    let token = "";
    for (let page = 0; page < 200; page++) {
      const path = token ? `/v1/approvals?pageToken=${enc(token)}` : "/v1/approvals";
      const { data } = await this.#call<{
        approvals?: Array<{ claims?: Claims } & Claims>;
        pagination?: { nextPageToken?: string };
      }>("GET", path, { bearer: this.#ownerToken() });
      for (const a of data.approvals ?? []) {
        const c: Claims = a.claims ?? a;
        if (c.runId?.urn !== runId) continue;
        found.push({
          requestId: c.requestId?.urn ?? "",
          runId,
          tool: c.targetToolName ?? "",
          message: c.approvalMessage ?? "",
          requestedArgs: (c.requestedArgs ?? {}) as Record<string, unknown>,
        });
      }
      token = data.pagination?.nextPageToken ?? "";
      if (!token) break;
    }
    return found;
  }

  /** Answer an approval as the App's owner. An App key is refused (403); this uses `ownerToken`. */
  async decide(requestId: string, decision: Decision, reason?: string): Promise<void> {
    const body: Record<string, unknown> = {
      requestId: { urn: requestId },
      decision: decision === "approve" ? "HITL_DECISION_APPROVED" : "HITL_DECISION_REJECTED",
    };
    if (decision === "reject") body["rejectionReason"] = reason ?? "rejected by the App";
    await this.#call("POST", `/v1/approvals/${enc(requestId)}/decide`, {
      body,
      bearer: this.#ownerToken(),
    });
  }

  #ownerToken(): string {
    if (!this.#owner) {
      throw new Error("this call needs ownerToken: approvals go to the App owner, not the App key");
    }
    return this.#owner;
  }
}

export function createClient(opts: ClientOptions): AppClient {
  return new AppClient(opts);
}

function answerOf(payload: string | undefined): string | undefined {
  try {
    const v = JSON.parse(payload ?? "") as { answer?: unknown };
    return typeof v.answer === "string" ? v.answer : undefined;
  } catch {
    return undefined;
  }
}

function sleep(ms: number, signal?: AbortSignal): Promise<void> {
  if (signal?.aborted) return Promise.resolve();
  return new Promise((resolve) => {
    const t = setTimeout(resolve, ms);
    signal?.addEventListener("abort", () => {
      clearTimeout(t);
      resolve();
    }, { once: true });
  });
}
