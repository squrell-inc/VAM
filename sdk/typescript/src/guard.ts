/**
 * An App key is a secret that can start runs as the App's owner. It belongs in a backend, never
 * in a page, so the SDK refuses to load where a browser's `window` exists.
 */
export function refuseInBrowser(globals: Record<string, unknown> = globalThis as Record<string, unknown>): void {
  if (
    typeof globals["window"] !== "undefined" ||
    typeof globals["document"] !== "undefined" ||
    typeof globals["importScripts"] === "function" ||
    typeof globals["WorkerGlobalScope"] !== "undefined"
  ) {
    throw new Error(
      "@squrell/app-sdk holds an App key and must run in a backend, not in a browser. " +
        "Call your own server and let it use the SDK.",
    );
  }
}
