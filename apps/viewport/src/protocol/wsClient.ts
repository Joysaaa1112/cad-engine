import { decodeMeshFrame } from "./meshDecoder";
import type {
  ConnectionStatus,
  DecodedBodyMesh,
  PickParams,
  WsClientMessage,
  WsServerMessage,
} from "./types";

/** Default daemon WebSocket URL served by `cad-mcp`. */
export const DEFAULT_WS_URL = "ws://127.0.0.1:8765/ws";

const DEFAULT_INITIAL_RECONNECT_DELAY_MS = 500;
const DEFAULT_MAX_RECONNECT_DELAY_MS = 4000;
const WS_READY_STATE_OPEN = 1;

/** Minimal WebSocket interface compatible with browser `WebSocket` and test doubles. */
export interface WebSocketLike {
  binaryType: string;
  readyState: number;
  onopen: ((ev: unknown) => void) | null;
  onclose: ((ev: unknown) => void) | null;
  onerror: ((ev: unknown) => void) | null;
  onmessage: ((ev: { data: unknown }) => void) | null;
  send(data: string): void;
  close(): void;
}

/** Configuration options for {@link DaemonWsClient}. */
export interface DaemonWsClientOptions {
  createWebSocket?: (url: string) => WebSocketLike;
  initialReconnectDelayMs?: number;
  maxReconnectDelayMs?: number;
}

/** Event callbacks emitted by {@link DaemonWsClient}. */
export interface DaemonWsListeners {
  onStatusChange?: (status: ConnectionStatus) => void;
  onServerMessage?: (message: WsServerMessage) => void;
  onMeshFrame?: (mesh: DecodedBodyMesh) => void;
  onDecodeError?: (error: Error) => void;
}

/**
 * WebSocket client for the `cad-mcp` live viewport protocol.
 *
 * Manages binary `arraybuffer` framing, typed command serialization, bounded
 * exponential reconnect backoff (`500ms -> 4000ms`), and automatic
 * re-subscription to the active `doc_id` across reconnects.
 */
export class DaemonWsClient {
  private readonly url: string;
  private readonly createWebSocket: (url: string) => WebSocketLike;
  private readonly initialReconnectDelayMs: number;
  private readonly maxReconnectDelayMs: number;
  private readonly listeners = new Set<DaemonWsListeners>();

  private socket: WebSocketLike | null = null;
  private status: ConnectionStatus = "disconnected";
  private activeDocId: string | null = null;
  private shouldReconnect = false;
  private reconnectDelayMs: number;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(
    url: string = DEFAULT_WS_URL,
    options: DaemonWsClientOptions = {},
  ) {
    this.url = url;
    this.createWebSocket =
      options.createWebSocket ??
      ((wsUrl) => new WebSocket(wsUrl) as unknown as WebSocketLike);
    this.initialReconnectDelayMs =
      options.initialReconnectDelayMs ?? DEFAULT_INITIAL_RECONNECT_DELAY_MS;
    this.maxReconnectDelayMs =
      options.maxReconnectDelayMs ?? DEFAULT_MAX_RECONNECT_DELAY_MS;
    this.reconnectDelayMs = this.initialReconnectDelayMs;
  }

  /** Registers event callbacks and returns an unsubscribe handle. */
  on(listeners: DaemonWsListeners): () => void {
    this.listeners.add(listeners);
    return () => {
      this.listeners.delete(listeners);
    };
  }

  /** Returns the current WebSocket connection lifecycle status. */
  getStatus(): ConnectionStatus {
    return this.status;
  }

  /** Returns the currently subscribed document ID, if any. */
  getActiveDocId(): string | null {
    return this.activeDocId;
  }

  /** Initiates a WebSocket connection and enables bounded auto-reconnect. */
  connect(): void {
    this.shouldReconnect = true;
    if (this.socket !== null) {
      return;
    }
    this.clearReconnectTimer();
    this.reconnectDelayMs = this.initialReconnectDelayMs;
    this.openSocket();
  }

  /** Closes any active socket and cancels pending reconnect attempts. */
  disconnect(): void {
    this.shouldReconnect = false;
    this.clearReconnectTimer();
    if (this.socket !== null) {
      const sock = this.socket;
      this.socket = null;
      this.detachSocketHandlers(sock);
      sock.close();
    }
    this.setStatus("disconnected");
  }

  /** Requests the daemon's current list of open documents. */
  listDocs(): boolean {
    return this.sendCommand({ type: "list_docs" });
  }

  /** Subscribes to live state and `CMESH1` mesh updates for `docId`. */
  subscribe(docId: string): boolean {
    this.activeDocId = docId;
    return this.sendCommand({ type: "subscribe", doc_id: docId });
  }

  /** Unsubscribes from the currently active document. */
  unsubscribe(): boolean {
    this.activeDocId = null;
    return this.sendCommand({ type: "unsubscribe" });
  }

  /** Sends a face/edge/vertex pick or hover inspection request. */
  pick(params: PickParams): boolean {
    const msg: WsClientMessage = {
      type: "pick",
      doc_id: params.docId,
      kind: params.kind,
      index: params.index,
      ...(params.body !== undefined ? { body: params.body } : {}),
      ...(params.append !== undefined ? { append: params.append } : {}),
      ...(params.hover !== undefined ? { hover: params.hover } : {}),
    };
    return this.sendCommand(msg);
  }

  /** Clears the active selection for `docId`. */
  clearSelection(docId: string): boolean {
    return this.sendCommand({ type: "clear_selection", doc_id: docId });
  }

  /** Sets or updates a parametric expression on `docId`. */
  setParam(docId: string, name: string, expression: string): boolean {
    return this.sendCommand({
      type: "set_param",
      doc_id: docId,
      name,
      expression,
    });
  }

  /** Sets the feature tree rollback cursor on `docId`. */
  setRollback(docId: string, cursor: string | null): boolean {
    return this.sendCommand({ type: "set_rollback", doc_id: docId, cursor });
  }

  /** Toggles feature suppression on `docId`. */
  suppressFeature(
    docId: string,
    featureId: string,
    suppressed: boolean,
  ): boolean {
    return this.sendCommand({
      type: "suppress_feature",
      doc_id: docId,
      feature_id: featureId,
      suppressed,
    });
  }

  /** Undoes the latest reversible mutation on `docId`. */
  undo(docId: string): boolean {
    return this.sendCommand({ type: "undo", doc_id: docId });
  }

  /** Redoes the latest undone mutation on `docId`. */
  redo(docId: string): boolean {
    return this.sendCommand({ type: "redo", doc_id: docId });
  }

  private openSocket(): void {
    this.setStatus("connecting");
    const sock = this.createWebSocket(this.url);
    sock.binaryType = "arraybuffer";
    this.socket = sock;

    sock.onopen = () => {
      if (this.socket !== sock) {
        return;
      }
      this.reconnectDelayMs = this.initialReconnectDelayMs;
      this.setStatus("connected");
      if (this.activeDocId !== null) {
        this.sendCommand({ type: "subscribe", doc_id: this.activeDocId });
      }
    };

    sock.onmessage = (event) => {
      if (this.socket !== sock) {
        return;
      }
      this.handleIncomingData(event.data);
    };

    sock.onerror = () => {
      // Browser WebSockets follow `onerror` with `onclose`, which drives reconnect.
    };

    sock.onclose = () => {
      if (this.socket !== sock) {
        return;
      }
      this.socket = null;
      this.detachSocketHandlers(sock);
      this.setStatus("disconnected");
      if (this.shouldReconnect) {
        this.scheduleReconnect();
      }
    };
  }

  private handleIncomingData(data: unknown): void {
    if (typeof data === "string") {
      try {
        const parsed = JSON.parse(data) as WsServerMessage;
        if (
          parsed === null ||
          typeof parsed !== "object" ||
          typeof parsed.type !== "string"
        ) {
          throw new Error("Invalid WebSocket JSON payload");
        }
        for (const listener of this.listeners) {
          listener.onServerMessage?.(parsed);
        }
      } catch (err) {
        this.notifyDecodeError(err);
      }
      return;
    }

    if (data instanceof ArrayBuffer || ArrayBuffer.isView(data)) {
      this.decodeAndEmitMesh(data);
      return;
    }

    if (typeof Blob !== "undefined" && data instanceof Blob) {
      void data
        .arrayBuffer()
        .then((buf) => this.decodeAndEmitMesh(buf))
        .catch((err) => this.notifyDecodeError(err));
    }
  }

  private decodeAndEmitMesh(data: ArrayBuffer | ArrayBufferView): void {
    try {
      const mesh = decodeMeshFrame(data);
      for (const listener of this.listeners) {
        listener.onMeshFrame?.(mesh);
      }
    } catch (err) {
      this.notifyDecodeError(err);
    }
  }

  private sendCommand(message: WsClientMessage): boolean {
    if (this.socket === null || this.socket.readyState !== WS_READY_STATE_OPEN) {
      return false;
    }
    this.socket.send(JSON.stringify(message));
    return true;
  }

  private scheduleReconnect(): void {
    this.clearReconnectTimer();
    const delay = this.reconnectDelayMs;
    this.reconnectDelayMs = Math.min(
      this.reconnectDelayMs * 2,
      this.maxReconnectDelayMs,
    );
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      if (this.shouldReconnect && this.socket === null) {
        this.openSocket();
      }
    }, delay);
  }

  private clearReconnectTimer(): void {
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
  }

  private detachSocketHandlers(sock: WebSocketLike): void {
    sock.onopen = null;
    sock.onclose = null;
    sock.onerror = null;
    sock.onmessage = null;
  }

  private setStatus(nextStatus: ConnectionStatus): void {
    if (this.status === nextStatus) {
      return;
    }
    this.status = nextStatus;
    for (const listener of this.listeners) {
      listener.onStatusChange?.(nextStatus);
    }
  }

  private notifyDecodeError(err: unknown): void {
    const error = err instanceof Error ? err : new Error(String(err));
    for (const listener of this.listeners) {
      listener.onDecodeError?.(error);
    }
  }
}
