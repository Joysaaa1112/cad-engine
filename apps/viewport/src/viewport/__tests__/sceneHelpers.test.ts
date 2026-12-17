import { describe, expect, it } from "vitest";
import * as THREE from "three";
import type { DecodedBodyMesh } from "../../protocol/types";
import {
  SECTION_DISCARD_GLSL,
  SOLID_PICK_FRAGMENT_SHADER,
  SOLID_VISUAL_FRAGMENT_SHADER,
  EDGE_PICK_FRAGMENT_SHADER,
  EDGE_VISUAL_FRAGMENT_SHADER,
  buildEdgeBufferGeometry,
  buildSolidBufferGeometry,
  collectBodyHighlightIds,
  computeMeshesBounds,
  computeSectionPlaneUniform,
  getViewPresetDirection,
  resolveBodyHoverIds,
} from "../CadSceneController";
import { resetHoverOnTabSwitch, syncBoundsState } from "../CadViewport";

function makeSampleMesh(bodyName = "body_0"): DecodedBodyMesh {
  return {
    docId: "doc_1",
    bodyName,
    docVersion: 1,
    vertexCount: 3,
    indexCount: 3,
    faceRangeCount: 1,
    edgeCount: 1,
    edgeVertexCount: 2,
    positions: new Float32Array([0, 0, 0, 20, 0, 0, 0, 10, 5]),
    normals: new Float32Array([0, 0, 1, 0, 0, 1, 0, 0, 1]),
    faceIds: new Uint32Array([4, 4, 4]),
    indices: new Uint32Array([0, 1, 2]),
    edgePositions: new Float32Array([0, 0, 0, 20, 0, 0]),
    edgeIds: new Uint32Array([7, 7]),
  };
}

describe("CadSceneController pure geometry, +Z-up camera, section & shader helpers", () => {
  it("computes +Z-up view preset directions with valid right-handed camera framing", () => {
    const up = new THREE.Vector3(0, 0, 1);

    const front = getViewPresetDirection("Front");
    expect(front.toArray()).toEqual([0, -1, 0]);
    // Forward is +Y, right = forward x up = +X
    const frontRight = front.clone().negate().cross(up).normalize();
    expect(frontRight.x).toBeCloseTo(1);

    const right = getViewPresetDirection("Right");
    expect(right.toArray()).toEqual([1, 0, 0]);

    const top = getViewPresetDirection("Top");
    expect(top.z).toBeGreaterThan(0.999);
    // Top view keeps +X pointing right on screen
    const topRight = top.clone().negate().cross(up).normalize();
    expect(topRight.x).toBeCloseTo(1);

    const iso = getViewPresetDirection("Iso");
    expect(iso.x).toBeGreaterThan(0);
    expect(iso.y).toBeLessThan(0);
    expect(iso.z).toBeGreaterThan(0);
    expect(iso.length()).toBeCloseTo(1);
  });

  it("builds solid and edge BufferGeometries with Float32BufferAttribute IDs and accurate bounds", () => {
    const mesh = makeSampleMesh("body_0");
    const solidGeo = buildSolidBufferGeometry(mesh);
    expect(solidGeo.getAttribute("position")).toBeInstanceOf(THREE.Float32BufferAttribute);
    expect(solidGeo.getAttribute("normal")).toBeInstanceOf(THREE.Float32BufferAttribute);
    const faceAttr = solidGeo.getAttribute("aFaceId");
    expect(faceAttr).toBeInstanceOf(THREE.Float32BufferAttribute);
    expect(Array.from(faceAttr.array)).toEqual([4, 4, 4]);
    expect(solidGeo.getIndex()?.count).toBe(3);

    const edgeGeo = buildEdgeBufferGeometry(mesh);
    expect(edgeGeo.getAttribute("position")).toBeInstanceOf(THREE.Float32BufferAttribute);
    const edgeAttr = edgeGeo.getAttribute("aEdgeId");
    expect(edgeAttr).toBeInstanceOf(THREE.Float32BufferAttribute);
    expect(Array.from(edgeAttr.array)).toEqual([7, 7]);

    const bounds = computeMeshesBounds({ body_0: mesh });
    expect(bounds.min.toArray()).toEqual([0, 0, 0]);
    expect(bounds.max.toArray()).toEqual([20, 10, 5]);
  });

  it("computes consistent section plane uniforms for axis, offset, and flipped state", () => {
    const normalZ = computeSectionPlaneUniform({
      enabled: true,
      axis: "z",
      offset: 12.5,
      flipped: false,
    });
    expect(normalZ.toArray()).toEqual([0, 0, 1, 12.5]);

    const flippedX = computeSectionPlaneUniform({
      enabled: true,
      axis: "x",
      offset: -3,
      flipped: true,
    });
    expect(flippedX.toArray()).toEqual([-1, 0, 0, 3]);
  });

  it("shares the exact same section plane fragment discard snippet across visual and pick shaders", () => {
    expect(SOLID_VISUAL_FRAGMENT_SHADER).toContain(SECTION_DISCARD_GLSL);
    expect(SOLID_PICK_FRAGMENT_SHADER).toContain(SECTION_DISCARD_GLSL);
    expect(EDGE_VISUAL_FRAGMENT_SHADER).toContain(SECTION_DISCARD_GLSL);
    expect(EDGE_PICK_FRAGMENT_SHADER).toContain(SECTION_DISCARD_GLSL);
  });

  it("resolves per-body selection and hover highlight keys cleanly", () => {
    const faces = new Set(["body_0:2", "body_0:Face:5", "body_1:1", "*:9", "body_0:Edge:4"]);
    expect(collectBodyHighlightIds(faces, "body_0", "Face")).toEqual([2, 5, 9]);
    expect(collectBodyHighlightIds(faces, "body_1", "Face")).toEqual([1, 9]);

    expect(resolveBodyHoverIds("body_0:Edge:3", "body_0")).toEqual({ faceId: -1, edgeId: 3 });
    expect(resolveBodyHoverIds("body_0:Face:6", "body_0")).toEqual({ faceId: 6, edgeId: -1 });
    expect(resolveBodyHoverIds("body_0:Edge:3", "body_1")).toEqual({ faceId: -1, edgeId: -1 });
    expect(resolveBodyHoverIds("body_0:8", "body_0")).toEqual({ faceId: 8, edgeId: 8 });
    expect(resolveBodyHoverIds(null, "body_0")).toEqual({ faceId: -1, edgeId: -1 });
  });

  it("resets lastHoverKeyRef and tracks bounds transitions across tab switches", () => {
    const prevDocRef = { current: "doc_a" as string | null };
    const lastHoverRef = { current: "body_0:Face:2" as string | null };

    // Mesh refresh on the same activeDocId preserves lastHoverKeyRef
    expect(resetHoverOnTabSwitch(prevDocRef, lastHoverRef, "doc_a")).toBe(false);
    expect(lastHoverRef.current).toBe("body_0:Face:2");

    // Tab switch resets lastHoverKeyRef so identical key on doc_b will emit hover
    expect(resetHoverOnTabSwitch(prevDocRef, lastHoverRef, "doc_b")).toBe(true);
    expect(prevDocRef.current).toBe("doc_b");
    expect(lastHoverRef.current).toBeNull();

    // Bounds tracking: identical bounds across tab switch do not re-emit; empty tab emits null
    const lastBoundsRef = {
      current: null as { min: [number, number, number]; max: [number, number, number] } | null,
    };
    const boundsA = {
      min: [0, 0, 10] as [number, number, number],
      max: [20, 20, 50] as [number, number, number],
    };
    const boundsBIdentical = {
      min: [0, 0, 10] as [number, number, number],
      max: [20, 20, 50] as [number, number, number],
    };

    expect(syncBoundsState(lastBoundsRef, boundsA)).toBe(true);
    expect(lastBoundsRef.current).toEqual(boundsA);

    expect(syncBoundsState(lastBoundsRef, boundsBIdentical)).toBe(false);
    expect(lastBoundsRef.current).toEqual(boundsA);

    expect(syncBoundsState(lastBoundsRef, null)).toBe(true);
    expect(lastBoundsRef.current).toBeNull();

    expect(syncBoundsState(lastBoundsRef, boundsA)).toBe(true);
    expect(lastBoundsRef.current).toEqual(boundsA);
  });
});
