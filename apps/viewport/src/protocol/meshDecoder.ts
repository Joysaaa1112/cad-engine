import type { DecodedBodyMesh } from "./types";

/** 4-byte ASCII magic header identifying a `CMESH1` binary mesh frame. */
export const CMESH_MAGIC = "CMSH";

/** Binary protocol version for `CMESH1` mesh frames. */
export const CMESH_VERSION = 1;

const MAGIC_BYTES = [0x43, 0x4d, 0x53, 0x48] as const;
const HEADER_BYTES = 24;
const COUNTS_BYTES = 20;
const MIN_FRAME_BYTES = HEADER_BYTES + COUNTS_BYTES;

const utf8Decoder = new TextDecoder("utf-8", { fatal: true });

interface NormalizedBuffer {
  buffer: ArrayBuffer;
  byteOffset: number;
  byteLength: number;
}

function normalizeFrameInput(input: ArrayBuffer | ArrayBufferView): NormalizedBuffer {
  if (input instanceof ArrayBuffer) {
    return { buffer: input, byteOffset: 0, byteLength: input.byteLength };
  }
  if (input.byteOffset % 4 === 0 && input.buffer instanceof ArrayBuffer) {
    return {
      buffer: input.buffer,
      byteOffset: input.byteOffset,
      byteLength: input.byteLength,
    };
  }
  const alignedCopy = new Uint8Array(input.byteLength);
  alignedCopy.set(
    new Uint8Array(input.buffer, input.byteOffset, input.byteLength),
  );
  return {
    buffer: alignedCopy.buffer,
    byteOffset: 0,
    byteLength: alignedCopy.byteLength,
  };
}

function decodeUtf8(bytes: Uint8Array, fieldName: string): string {
  try {
    return utf8Decoder.decode(bytes);
  } catch {
    throw new Error(`Invalid UTF-8 in CMESH1 ${fieldName}`);
  }
}

/**
 * Decodes a 4-byte-aligned little-endian `CMESH1` binary frame into typed array views.
 *
 * When given an `ArrayBuffer` or a 4-byte-aligned `ArrayBufferView`, typed array fields
 * (`positions`, `normals`, `faceIds`, `indices`, `edgePositions`, `edgeIds`) are zero-copy
 * views backed directly by the input buffer.
 */
export function decodeMeshFrame(
  input: ArrayBuffer | ArrayBufferView,
): DecodedBodyMesh {
  const { buffer, byteOffset, byteLength } = normalizeFrameInput(input);

  if (byteLength < MIN_FRAME_BYTES) {
    throw new Error(
      `CMESH1 frame too short (${byteLength} bytes, need at least ${MIN_FRAME_BYTES})`,
    );
  }

  const headerBytes = new Uint8Array(buffer, byteOffset, HEADER_BYTES);
  for (let i = 0; i < MAGIC_BYTES.length; i++) {
    if (headerBytes[i] !== MAGIC_BYTES[i]) {
      throw new Error("Invalid CMESH1 magic header");
    }
  }

  const view = new DataView(buffer, byteOffset, byteLength);
  const version = view.getUint32(4, true);
  if (version !== CMESH_VERSION) {
    throw new Error(`Unsupported CMESH1 version: ${version}`);
  }

  const docVersionBig = view.getBigUint64(8, true);
  if (docVersionBig > BigInt(Number.MAX_SAFE_INTEGER)) {
    throw new Error(
      `CMESH1 doc_version exceeds JS safe integer range: ${docVersionBig.toString()}`,
    );
  }
  const docVersion = Number(docVersionBig);

  const docIdLen = view.getUint32(16, true);
  const bodyNameLen = view.getUint32(20, true);

  const docIdEnd = HEADER_BYTES + docIdLen;
  const bodyNameEnd = docIdEnd + bodyNameLen;
  if (bodyNameEnd > byteLength) {
    throw new Error(
      `Truncated CMESH1 header: have ${byteLength} bytes, need at least ${bodyNameEnd}`,
    );
  }

  // Compute 4-byte padding without 32-bit signed bitwise operators.
  const pad = (4 - (bodyNameEnd % 4)) % 4;
  const alignedHeaderEnd = bodyNameEnd + pad;
  const countsEnd = alignedHeaderEnd + COUNTS_BYTES;
  if (byteLength < countsEnd) {
    throw new Error(
      `Truncated CMESH1 header/counts: have ${byteLength} bytes, need ${countsEnd}`,
    );
  }

  const docId = decodeUtf8(
    new Uint8Array(buffer, byteOffset + HEADER_BYTES, docIdLen),
    "doc_id",
  );
  const bodyName = decodeUtf8(
    new Uint8Array(buffer, byteOffset + docIdEnd, bodyNameLen),
    "body_name",
  );

  const vertexCount = view.getUint32(alignedHeaderEnd, true);
  const indexCount = view.getUint32(alignedHeaderEnd + 4, true);
  const faceRangeCount = view.getUint32(alignedHeaderEnd + 8, true);
  const edgeCount = view.getUint32(alignedHeaderEnd + 12, true);
  const edgeVertexCount = view.getUint32(alignedHeaderEnd + 16, true);

  const posLen = vertexCount * 3;
  const normLen = posLen;
  const faceIdLen = vertexCount;
  const idxLen = indexCount;
  const edgePosLen = edgeVertexCount * 3;
  const edgeIdLen = edgeVertexCount;

  const totalWords =
    posLen + normLen + faceIdLen + idxLen + edgePosLen + edgeIdLen;
  const expectedTotalBytes = countsEnd + totalWords * 4;
  if (byteLength !== expectedTotalBytes) {
    throw new Error(
      `CMESH1 frame length mismatch: got ${byteLength} bytes, expected ${expectedTotalBytes}`,
    );
  }

  let cursor = byteOffset + countsEnd;
  const positions = new Float32Array(buffer, cursor, posLen);
  cursor += posLen * 4;
  const normals = new Float32Array(buffer, cursor, normLen);
  cursor += normLen * 4;
  const faceIds = new Uint32Array(buffer, cursor, faceIdLen);
  cursor += faceIdLen * 4;
  const indices = new Uint32Array(buffer, cursor, idxLen);
  cursor += idxLen * 4;
  const edgePositions = new Float32Array(buffer, cursor, edgePosLen);
  cursor += edgePosLen * 4;
  const edgeIds = new Uint32Array(buffer, cursor, edgeIdLen);

  return {
    docId,
    bodyName,
    docVersion,
    vertexCount,
    indexCount,
    faceRangeCount,
    edgeCount,
    edgeVertexCount,
    positions,
    normals,
    faceIds,
    indices,
    edgePositions,
    edgeIds,
  };
}
