import { DEFAULT_WS_URL } from "./wsClient";

/** Normalizes a user/Tauri daemon endpoint URL to a WebSocket `/ws` URL. */
export function normalizeDaemonWsUrl(raw: string): string | null {
  const trimmed = raw.trim();
  if (trimmed.length === 0 || /\s/.test(trimmed)) {
    return null;
  }

  let candidate = trimmed;
  if (!/^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(candidate)) {
    candidate = `ws://${candidate}`;
  } else if (/^http:\/\//i.test(candidate)) {
    candidate = `ws://${candidate.slice("http://".length)}`;
  } else if (/^https:\/\//i.test(candidate)) {
    candidate = `wss://${candidate.slice("https://".length)}`;
  }

  try {
    const parsed = new URL(candidate);
    if (
      (parsed.protocol !== "ws:" && parsed.protocol !== "wss:") ||
      parsed.host.length === 0
    ) {
      return null;
    }
    if (parsed.pathname === "" || parsed.pathname === "/") {
      parsed.pathname = "/ws";
    }
    return parsed.toString();
  } catch {
    return null;
  }
}

/** Extracts and normalizes the `?daemon=` query parameter, if present and valid. */
export function extractDaemonParam(search: string): string | null {
  const raw = new URLSearchParams(search).get("daemon");
  if (raw === null) {
    return null;
  }
  return normalizeDaemonWsUrl(raw);
}

function detectTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

/**
 * Resolves the daemon URL synchronously when possible (`?daemon=` or non-Tauri default).
 * Returns `null` when inside Tauri without a `?daemon=` override so the caller can await IPC.
 */
export function resolveSyncDaemonUrl(
  search: string = typeof window !== "undefined" ? window.location.search : "",
  isTauri: boolean = detectTauriRuntime(),
): string | null {
  const fromQuery = extractDaemonParam(search);
  if (fromQuery !== null) {
    return fromQuery;
  }
  return isTauri ? null : DEFAULT_WS_URL;
}

export interface ResolveDaemonUrlOptions {
  search?: string;
  isTauri?: boolean;
  invokeTauri?: (command: string) => Promise<string>;
}

/**
 * Resolves the daemon WebSocket URL in strict priority order:
 * 1. `?daemon=` URL query parameter (normalized to `ws://` + `/ws`)
 * 2. Tauri v2 `get_daemon_url` IPC command when `"__TAURI_INTERNALS__" in window`
 * 3. Default `ws://127.0.0.1:8765/ws`
 */
export async function resolveDaemonUrl(
  options: ResolveDaemonUrlOptions = {},
): Promise<string> {
  const search =
    options.search ??
    (typeof window !== "undefined" ? window.location.search : "");
  const fromQuery = extractDaemonParam(search);
  if (fromQuery !== null) {
    return fromQuery;
  }

  const isTauri = options.isTauri ?? detectTauriRuntime();
  if (isTauri) {
    try {
      const invokeFn =
        options.invokeTauri ??
        (async (command: string) => {
          const { invoke } = await import("@tauri-apps/api/core");
          return invoke<string>(command);
        });
      const tauriUrl = await invokeFn("get_daemon_url");
      const normalized = normalizeDaemonWsUrl(tauriUrl);
      if (normalized !== null) {
        return normalized;
      }
    } catch {
      // Fall back to default localhost daemon endpoint if Tauri IPC fails.
    }
  }

  return DEFAULT_WS_URL;
}
