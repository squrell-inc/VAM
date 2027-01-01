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

/** What an `AppDataError` is about. */
export type AppDataErrorCode =
  | "app_data_choice_needed"
  | "app_data_delete_begun"
  | "app_data_unavailable"
  | "app_data_not_saved";

/** Apps with data stand in the way of what was asked, such as `deleteSpace` without a choice. */
export class AppDataError extends VamError {
  readonly errorCode: AppDataErrorCode;
  /** Why data can't be read or removed, such as `disk_full` or `deleting`. */
  readonly reason: string | undefined;
  /** The apps that are deleted already, though the whole failed. */
  readonly deletedPageIds: string[];
  /** The app that could not be deleted or kept. */
  readonly failedPageId: string | undefined;

  constructor(
    base: VamError,
    errorCode: AppDataErrorCode,
    more: { reason?: unknown; deletedPageIds?: unknown; failedPageId?: unknown } = {},
  ) {
    super(base.status, base.code, base.message, base.retryable, base.retryAfterSeconds);
    this.name = "AppDataError";
    this.errorCode = errorCode;
    this.reason = typeof more.reason === "string" ? more.reason : undefined;
    this.deletedPageIds = Array.isArray(more.deletedPageIds)
      ? more.deletedPageIds.filter((id) => typeof id === "string")
      : [];
    this.failedPageId = typeof more.failedPageId === "string" ? more.failedPageId : undefined;
  }
}

const APP_DATA: ReadonlySet<unknown> = new Set<AppDataErrorCode>([
  "app_data_choice_needed",
  "app_data_delete_begun",
  "app_data_unavailable",
  "app_data_not_saved",
]);

const QUOTA = /^(app_run_quota|app_space_rate):.*?(\d+)s\s*$/s;

/** What a `LevelError` is about. */
export type LevelErrorCode = "level_too_low" | "level_not_allowed" | "approvers_only";

/** A level on a shared app is too low for the press, the button is for approvers only, or a level
 *  can't be given to the whole company. */
export class LevelError extends VamError {
  readonly errorCode: LevelErrorCode;

  constructor(base: VamError, errorCode: LevelErrorCode) {
    super(base.status, base.code, base.message, false);
    this.name = "LevelError";
    this.errorCode = errorCode;
  }
}

/** Turn an error answer into the most specific error class. */
export function toError(status: number, bodyText: string, retryAfterHeader: string | null): VamError {
  let code = "UNKNOWN";
  let message = bodyText.slice(0, 300) || `HTTP ${status}`;
  let retryable = status === 429 || status === 503;
  let body: { [key: string]: unknown } = {};
  try {
    body = (JSON.parse(bodyText) ?? {}) as typeof body;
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
  if (APP_DATA.has(body["errorCode"])) {
    return new AppDataError(base, body["errorCode"] as AppDataErrorCode, body);
  }
  if (body["errorCode"] === "level_too_low" || body["errorCode"] === "approvers_only") {
    return new LevelError(base, body["errorCode"]);
  }
  // The audience route names this one at the start of its message.
  if (status === 400 && message.startsWith("level_not_allowed:")) {
    return new LevelError(base, "level_not_allowed");
  }
  if (status === 403 && /limit/i.test(message)) return new LimitDeniedError(base);
  return base;
}
