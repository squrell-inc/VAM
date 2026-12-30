export { AppClient, createClient } from "./client.ts";
export type { ClientOptions, FollowOptions, StartRunOptions } from "./client.ts";
export { AppDataError, LevelError, LimitDeniedError, QuotaError, VamError } from "./errors.ts";
export type { AppDataErrorCode, LevelErrorCode, QuotaReason } from "./errors.ts";
export { mergeSurface } from "./surface.ts";
export type {
  Surface,
  SurfaceNarrowing,
  SurfacePreset,
  SurfaceRecord,
  SurfaceShow,
  SurfaceTools,
} from "./surface.ts";
export { TERMINAL_STATES } from "./types.ts";
export type {
  ApprovalRequest,
  Decision,
  PendingApproval,
  RunEvent,
  RunHandle,
  RunStatus,
  Space,
  SpaceHandle,
  SpaceUsage,
  Usage,
} from "./types.ts";
