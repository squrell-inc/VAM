/** A refusal from vamd: the HTTP status, vamd's error code and message, and what to do next. */
export class VamError extends Error {
  readonly status: number;
  readonly code: string;
  readonly retryable: boolean;
  /** Seconds to wait before a retry, when vamd named a delay. */
  readonly retryAfterSeconds: number | undefined;
  /** The request that was refused, such as `POST /v1/runs`. Never carries a key. */
  request: string | undefined;

  constructor(
    status: number,
    code: string,
    message: string,
    retryable: boolean,
    retryAfterSeconds?: number,
  ) {
    super(message);
    this.name = "VamError";
    this.status = status;
    this.code = code;
    this.retryable = retryable;
    this.retryAfterSeconds = retryAfterSeconds;
  }
}

/** Which App limit a 429 hit: concurrent runs, or Space creates per minute. */
export type QuotaReason = "app_run_quota" | "app_space_rate";

/** The App is over a quota set in Phase 6. Wait `retryAfterSeconds` and try again. */
export class QuotaError extends VamError {
  readonly reason: QuotaReason;

  constructor(base: VamError, reason: QuotaReason) {
    super(base.status, base.code, base.message, true, base.retryAfterSeconds);
    this.name = "QuotaError";
    this.reason = reason;
  }
}

/** The App's own limit refused a tool, a host or a secret. Not retryable. */
export class LimitDeniedError extends VamError {
  constructor(base: VamError) {
    super(base.status, base.code, base.message, false);
    this.name = "LimitDeniedError";
  }
}

const QUOTA = /^(app_run_quota|app_space_rate):.*?(\d+)s\s*$/s;

/** Turn an error answer into the most specific error class. */
export function toError(status: number, bodyText: string, retryAfterHeader: string | null): VamError {
  let code = "UNKNOWN";
  let message = bodyText.slice(0, 300) || `HTTP ${status}`;
  let retryable = status === 429 || status === 503;
  try {
    const body = JSON.parse(bodyText) as { code?: unknown; message?: unknown; retryable?: unknown };
    if (typeof body.code === "string") code = body.code;
    if (typeof body.message === "string") message = body.message;
    if (typeof body.retryable === "boolean") retryable = body.retryable;
  } catch {
    // not JSON: keep the text
  }
  const header = retryAfterHeader === null ? NaN : Number(retryAfterHeader);
  let retryAfter = Number.isFinite(header) ? header : undefined;
  const quota = status === 429 ? QUOTA.exec(message) : null;
  if (quota?.[1] !== undefined) {
    retryAfter ??= Number(quota[2]);
    return new QuotaError(
      new VamError(status, code, message, true, retryAfter),
      quota[1] as QuotaReason,
    );
  }
  const base = new VamError(status, code, message, retryable, retryAfter);
  if (status === 403 && /limit/i.test(message)) return new LimitDeniedError(base);
  return base;
}
