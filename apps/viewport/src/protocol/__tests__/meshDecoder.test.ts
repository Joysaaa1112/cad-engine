import { describe, expect, it } from "vitest";
import { CMESH_MAGIC, CMESH_VERSION, decodeMeshFrame } from "../meshDecoder";

interface SyntheticMeshInput {
  magic?: string;
  version?: number;
  docVersion?: bigint;
  docId: string;
  bodyName: string;
  faceRangeCount?: number;
  edgeCount?: number;
  positions?: number[];
  normals?: number[];
  faceIds?: number[];
  indices?: number[];
  edgePositions?: number[];
  edgeIds?: number[];
}

function encodeSyntheticCmesh1(input: SyntheticMeshInput): ArrayBuffer {
  const encoder = new TextEncoder();
  const magicBytes = encoder.encode(input.magic ?? CMESH_MAGIC);
  const docIdBytes = encoder.encode(input.docId);
  const bodyNameBytes = encoder.encode(input.bodyName);

  const positions = input.positions ?? [0, 0, 0, 1, 0, 0, 0, 1, 0];
  const normals = input.normals ?? [0, 0, 1, 0, 0, 1, 0, 0, 1];
  const faceIds = input.faceIds ?? [5, 5, 5];
  const indices = input.indices ?? [0, 1, 2];
  const edgePositions = input.edgePositions ?? [0, 0, 0, 1, 0, 0];
  const edgeIds = input.edgeIds ?? [3, 3];

  const vertexCount = faceIds.length;
  const indexCount = indices.length;
  const faceRangeCount = input.faceRangeCount ?? (vertexCount > 0 ? 1 : 0);
  const edgeVertexCount = edgeIds.length;
  const edgeCount = input.edgeCount ?? (edgeVertexCount > 0 ? 1 : 0);

  const rawHeaderEnd = 24 + docIdBytes.length + bodyNameBytes.length;
  const alignedHeaderEnd = (rawHeaderEnd + 3) & ~3;
  const countsEnd = alignedHeaderEnd + 20;
  const totalWords =
    positions.length +
    normals.length +
    faceIds.length +
    indices.length +
    edgePositions.length +
    edgeIds.length;
  const totalBytes = countsEnd + totalWords * 4;

  const buffer = new ArrayBuffer(totalBytes);
  const bytes = new Uint8Array(buffer);
  const view = new DataView(buffer);

  bytes.set(magicBytes.subarray(0, 4), 0);
  view.setUint32(4, input.version ?? CMESH_VERSION, true);
  view.setBigUint64(8, input.docVersion ?? 7n, true);
  view.setUint32(16, docIdBytes.length, true);
  view.setUint32(20, bodyNameBytes.length, true);
  bytes.set(docIdBytes, 24);
  bytes.set(bodyNameBytes, 24 + docIdBytes.length);

  view.setUint32(alignedHeaderEnd, vertexCount, true);
  view.setUint32(alignedHeaderEnd + 4, indexCount, true);
  view.setUint32(alignedHeaderEnd + 8, faceRangeCount, true);
  view.setUint32(alignedHeaderEnd + 12, edgeCount, true);
  view.setUint32(alignedHeaderEnd + 16, edgeVertexCount, true);

  let offset = countsEnd;
  for (const v of positions) {
    view.setFloat32(offset, v, true);
    offset += 4;
  }
  for (const n of normals) {
    view.setFloat32(offset, n, true);
    offset += 4;
  }
  for (const f of faceIds) {
    view.setUint32(offset, f, true);
    offset += 4;
  }
  for (const idx of indices) {
    view.setUint32(offset, idx, true);
    offset += 4;
  }
  for (const ep of edgePositions) {
    view.setFloat32(offset, ep, true);
    offset += 4;
  }
  for (const eid of edgeIds) {
    view.setUint32(offset, eid, true);
    offset += 4;
  }

  return buffer;
}

describe("decodeMeshFrame (CMESH1)", () => {
  it("decodes all mod-4 header padding remainders with zero-copy views", () => {
    const cases: Array<{ docId: string; bodyName: string; expectedPad: number }> = [
      { docId: "ab", bodyName: "cd", expectedPad: 0 }, // 24 + 4 = 28 -> pad 0
      { docId: "abc", bodyName: "de", expectedPad: 3 }, // 24 + 5 = 29 -> pad 3
      { docId: "abcd", bodyName: "ef", expectedPad: 2 }, // 24 + 6 = 30 -> pad 2
      { docId: "abcde", bodyName: "fg", expectedPad: 1 }, // 24 + 7 = 31 -> pad 1
    ];

    for (const { docId, bodyName, expectedPad } of cases) {
      const frame = encodeSyntheticCmesh1({
        docId,
        bodyName,
        docVersion: 42n,
      });

      const rawEnd = 24 + docId.length + bodyName.length;
      expect((rawEnd + expectedPad) % 4).toBe(0);

      const decoded = decodeMeshFrame(frame);
      expect(decoded.docId).toBe(docId);
      expect(decoded.bodyName).toBe(bodyName);
      expect(decoded.docVersion).toBe(42);
      expect(decoded.vertexCount).toBe(3);
      expect(decoded.indexCount).toBe(3);
      expect(decoded.faceRangeCount).toBe(1);
      expect(decoded.edgeCount).toBe(1);
      expect(decoded.edgeVertexCount).toBe(2);
      expect(Array.from(decoded.positions)).toEqual([0, 0, 0, 1, 0, 0, 0, 1, 0]);
      expect(Array.from(decoded.normals)).toEqual([0, 0, 1, 0, 0, 1, 0, 0, 1]);
      expect(Array.from(decoded.faceIds)).toEqual([5, 5, 5]);
      expect(Array.from(decoded.indices)).toEqual([0, 1, 2]);
      expect(Array.from(decoded.edgePositions)).toEqual([0, 0, 0, 1, 0, 0]);
      expect(Array.from(decoded.edgeIds)).toEqual([3, 3]);

      // Zero-copy typed array views backed directly by the input ArrayBuffer
      expect(decoded.positions.buffer).toBe(frame);
      expect(decoded.normals.buffer).toBe(frame);
      expect(decoded.faceIds.buffer).toBe(frame);
      expect(decoded.indices.buffer).toBe(frame);
      expect(decoded.edgePositions.buffer).toBe(frame);
      expect(decoded.edgeIds.buffer).toBe(frame);
    }
  });

  it("handles multi-byte UTF-8 doc_id and body_name without RangeError", () => {
    const docId = "零件_A"; // 4 JS chars, 8 UTF-8 bytes
    const bodyName = "主体_αβ_1"; // 7 JS chars, 11 UTF-8 bytes -> 24+8+11=43 -> pad 1
    const frame = encodeSyntheticCmesh1({
      docId,
      bodyName,
      docVersion: 19n,
      positions: [1.5, -2.5, 3.25, 4, 5, 6, 7, 8, 9],
      faceIds: [11, 11, 11],
      edgeIds: [22, 22],
    });

    const decoded = decodeMeshFrame(frame);
    expect(decoded.docId).toBe(docId);
    expect(decoded.bodyName).toBe(bodyName);
    expect(decoded.docVersion).toBe(19);
    expect(decoded.positions[0]).toBeCloseTo(1.5);
    expect(decoded.positions[1]).toBeCloseTo(-2.5);
    expect(decoded.positions[2]).toBeCloseTo(3.25);
    expect(Array.from(decoded.faceIds)).toEqual([11, 11, 11]);
    expect(Array.from(decoded.edgeIds)).toEqual([22, 22]);
  });

  it("decodes empty mesh frames cleanly", () => {
    const frame = encodeSyntheticCmesh1({
      docId: "empty",
      bodyName: "body_0",
      docVersion: 1n,
      faceRangeCount: 0,
      edgeCount: 0,
      positions: [],
      normals: [],
      faceIds: [],
      indices: [],
      edgePositions: [],
      edgeIds: [],
    });

    const decoded = decodeMeshFrame(frame);
    expect(decoded.vertexCount).toBe(0);
    expect(decoded.indexCount).toBe(0);
    expect(decoded.edgeVertexCount).toBe(0);
    expect(decoded.positions.length).toBe(0);
    expect(decoded.indices.length).toBe(0);
    expect(decoded.edgePositions.length).toBe(0);
  });

  it("normalizes unaligned Uint8Array views without throwing RangeError", () => {
    const frame = encodeSyntheticCmesh1({ docId: "doc", bodyName: "b0" });
    const outer = new Uint8Array(frame.byteLength + 8);
    outer.set(new Uint8Array(frame), 1); // byteOffset % 4 === 1
    const unalignedView = outer.subarray(1, 1 + frame.byteLength);

    const decoded = decodeMeshFrame(unalignedView);
    expect(decoded.docId).toBe("doc");
    expect(decoded.bodyName).toBe("b0");
    expect(Array.from(decoded.faceIds)).toEqual([5, 5, 5]);

    outer.set(new Uint8Array(frame), 4); // byteOffset % 4 === 0 -> zero-copy
    const alignedView = outer.subarray(4, 4 + frame.byteLength);
    const decodedAligned = decodeMeshFrame(alignedView);
    expect(decodedAligned.positions.buffer).toBe(outer.buffer);
    expect(Array.from(decodedAligned.faceIds)).toEqual([5, 5, 5]);
  });

  it("rejects short, malformed, invalid-UTF8, unsupported-version, and mismatched frames", () => {
    expect(() => decodeMeshFrame(new ArrayBuffer(12))).toThrow(/short/i);

    const badMagic = encodeSyntheticCmesh1({
      magic: "NOPE",
      docId: "d",
      bodyName: "b",
    });
    expect(() => decodeMeshFrame(badMagic)).toThrow(/magic/i);

    const badVersion = encodeSyntheticCmesh1({
      version: 99,
      docId: "d",
      bodyName: "b",
    });
    expect(() => decodeMeshFrame(badVersion)).toThrow(/version/i);

    const badUtf8 = encodeSyntheticCmesh1({
      docId: "abcd",
      bodyName: "efgh",
    });
    new Uint8Array(badUtf8)[24] = 0xff;
    expect(() => decodeMeshFrame(badUtf8)).toThrow(/utf-8/i);

    const badBodyUtf8 = encodeSyntheticCmesh1({
      docId: "abcd",
      bodyName: "efgh",
    });
    new Uint8Array(badBodyUtf8)[28] = 0xff;
    expect(() => decodeMeshFrame(badBodyUtf8)).toThrow(/utf-8/i);

    const overflowLen = new ArrayBuffer(44);
    new Uint8Array(overflowLen).set(new TextEncoder().encode("CMSH"), 0);
    const overflowView = new DataView(overflowLen);
    overflowView.setUint32(4, 1, true);
    overflowView.setUint32(16, 0xffffffff, true);
    expect(() => decodeMeshFrame(overflowLen)).toThrow(/truncated/i);

    const valid = encodeSyntheticCmesh1({ docId: "doc", bodyName: "body" });
    const withTrailing = new Uint8Array(valid.byteLength + 4);
    withTrailing.set(new Uint8Array(valid), 0);
    expect(() => decodeMeshFrame(withTrailing.buffer)).toThrow(/length/i);

    const truncatedPayload = valid.slice(0, valid.byteLength - 4);
    expect(() => decodeMeshFrame(truncatedPayload)).toThrow(/length/i);

    const truncatedHeader = new ArrayBuffer(44);
    const hdrBytes = new Uint8Array(truncatedHeader);
    hdrBytes.set(new TextEncoder().encode("CMSH"), 0);
    const hdrView = new DataView(truncatedHeader);
    hdrView.setUint32(4, 1, true);
    hdrView.setUint32(16, 128, true); // doc_id_len larger than remaining bytes
    expect(() => decodeMeshFrame(truncatedHeader)).toThrow(/truncated/i);
  });
});
