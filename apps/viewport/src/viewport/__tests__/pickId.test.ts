import { describe, expect, it } from "vitest";
import {
  decodePickColor,
  encodePickColor,
  isClickGesture,
  samplePickWindow,
} from "../pickId";

function createPixelBuffer(width: number, height: number): Uint8Array {
  return new Uint8Array(width * height * 4);
}

function setPixel(
  pixels: Uint8Array,
  width: number,
  x: number,
  y: number,
  rgb: [number, number, number],
  alpha = 255,
): void {
  const offset = (y * width + x) * 4;
  pixels[offset] = rgb[0];
  pixels[offset + 1] = rgb[1];
  pixels[offset + 2] = rgb[2];
  pixels[offset + 3] = alpha;
}

describe("encodePickColor and decodePickColor", () => {
  it("never produces (0, 0, 0) for valid inputs and returns null for (0, 0, 0)", () => {
    expect(decodePickColor(0, 0, 0)).toBeNull();
    // Unbiased slot 0 (top 6 bits all zero) is also invalid/background
    expect(decodePickColor(0, 0, 1)).toBeNull();

    const minFace = encodePickColor(0, false, 0);
    expect(minFace).not.toEqual([0, 0, 0]);
    expect(minFace[0]).toBeGreaterThanOrEqual(4);
    expect(decodePickColor(...minFace)).toEqual({
      bodySlot: 0,
      isEdge: false,
      subIndex: 0,
      kind: "Face",
    });
  });

  it("roundtrips across bodySlot (0..62), isEdge (false/true), and subIndex (0..131071)", () => {
    const bodySlots = [0, 1, 7, 31, 61, 62];
    const subIndices = [0, 1, 255, 256, 65535, 65536, 65537, 131071];

    for (const bodySlot of bodySlots) {
      for (const isEdge of [false, true]) {
        for (const subIndex of subIndices) {
          const rgb = encodePickColor(bodySlot, isEdge, subIndex);
          expect(rgb[0]).toBeGreaterThanOrEqual(4);
          expect(rgb[0]).toBeLessThanOrEqual(255);
          expect(rgb[1]).toBeGreaterThanOrEqual(0);
          expect(rgb[1]).toBeLessThanOrEqual(255);
          expect(rgb[2]).toBeGreaterThanOrEqual(0);
          expect(rgb[2]).toBeLessThanOrEqual(255);

          const decoded = decodePickColor(rgb[0], rgb[1], rgb[2]);
          expect(decoded).toEqual({
            bodySlot,
            isEdge,
            subIndex,
            kind: isEdge ? "Edge" : "Face",
          });
        }
      }
    }
  });

  it("rejects out-of-range or non-integer bodySlot and subIndex inputs", () => {
    expect(() => encodePickColor(-1, false, 0)).toThrow();
    expect(() => encodePickColor(63, false, 0)).toThrow();
    expect(() => encodePickColor(1.5, false, 0)).toThrow();
    expect(() => encodePickColor(0, true, -1)).toThrow();
    expect(() => encodePickColor(0, true, 131072)).toThrow();
    expect(() => encodePickColor(0, true, 0.25)).toThrow();
    expect(() => encodePickColor(0, true, Number.NaN)).toThrow();
  });
});

describe("samplePickWindow (7x7 edge-priority sampling)", () => {
  it("prioritizes an edge hit within 3px over a center face hit", () => {
    const width = 9;
    const height = 9;
    const pixels = createPixelBuffer(width, height);

    // Center (4, 4) has Face 12 on body 0
    setPixel(pixels, width, 4, 4, encodePickColor(0, false, 12));
    // Diagonal pixel (6, 2) is (+2, -2) away (within ±3px window) and has Edge 5 on body 0
    setPixel(pixels, width, 6, 2, encodePickColor(0, true, 5));

    const hit = samplePickWindow(pixels, width, height, 4, 4, 3);
    expect(hit).toEqual({
      bodySlot: 0,
      isEdge: true,
      subIndex: 5,
      kind: "Edge",
    });
  });

  it("tie-breaks to the edge with smaller Euclidean distance from cursor", () => {
    const width = 11;
    const height = 11;
    const pixels = createPixelBuffer(width, height);

    // Center (5, 5) has Face 0
    setPixel(pixels, width, 5, 5, encodePickColor(0, false, 0));
    // Farther edge at (2, 3): dx = -3, dy = -2, distSq = 13
    setPixel(pixels, width, 2, 3, encodePickColor(0, true, 1));
    // Closer edge at (6, 4): dx = +1, dy = -1, distSq = 2
    setPixel(pixels, width, 6, 4, encodePickColor(1, true, 9));
    // Intermediate edge at (5, 8): dx = 0, dy = +3, distSq = 9
    setPixel(pixels, width, 5, 8, encodePickColor(0, true, 2));

    const hit = samplePickWindow(pixels, width, height, 5, 5, 3);
    expect(hit).toEqual({
      bodySlot: 1,
      isEdge: true,
      subIndex: 9,
      kind: "Edge",
    });
  });

  it("ignores edges outside the radiusPx window and falls back to center face hit", () => {
    const width = 11;
    const height = 11;
    const pixels = createPixelBuffer(width, height);

    // Center (5, 5) has Face 7
    setPixel(pixels, width, 5, 5, encodePickColor(2, false, 7));
    // Edge at (9, 5) is 4px away -> outside 7x7 (radius=3) window
    setPixel(pixels, width, 9, 5, encodePickColor(2, true, 3));

    expect(samplePickWindow(pixels, width, height, 5, 5, 3)).toEqual({
      bodySlot: 2,
      isEdge: false,
      subIndex: 7,
      kind: "Face",
    });

    // Edge at exact boundary (8, 5) is 3px away -> inside window
    setPixel(pixels, width, 8, 5, encodePickColor(2, true, 4));
    expect(samplePickWindow(pixels, width, height, 5, 5, 3)).toEqual({
      bodySlot: 2,
      isEdge: true,
      subIndex: 4,
      kind: "Edge",
    });
  });

  it("respects image bounds at corners and returns null on empty background", () => {
    const width = 5;
    const height = 5;
    const pixels = createPixelBuffer(width, height);

    // Empty background
    expect(samplePickWindow(pixels, width, height, 0, 0, 3)).toBeNull();
    expect(samplePickWindow(pixels, width, height, 4, 4, 3)).toBeNull();

    // Face at top-left corner (0, 0), edge at (2, 1)
    setPixel(pixels, width, 0, 0, encodePickColor(0, false, 3));
    setPixel(pixels, width, 2, 1, encodePickColor(0, true, 8));
    expect(samplePickWindow(pixels, width, height, 0, 0, 3)).toEqual({
      bodySlot: 0,
      isEdge: true,
      subIndex: 8,
      kind: "Edge",
    });

    // Center completely out of bounds returns null
    expect(samplePickWindow(pixels, width, height, 10, 10, 3)).toBeNull();
    expect(samplePickWindow(pixels, width, height, -5, -5, 3)).toBeNull();
  });
});

describe("isClickGesture (4px orbit drag threshold)", () => {
  it("accepts pointer travel strictly below 4px and rejects >= 4px drags", () => {
    expect(isClickGesture(100, 100, 100, 100)).toBe(true);
    expect(isClickGesture(100, 100, 103.9, 100)).toBe(true);
    expect(isClickGesture(100, 100, 104.0, 100)).toBe(false);
    expect(isClickGesture(100, 100, 100, 96.0)).toBe(false);
    // Diagonal (3, 3) => hypot ≈ 4.2426px >= 4
    expect(isClickGesture(100, 100, 103, 103)).toBe(false);
    // Diagonal (2, 3) => hypot ≈ 3.6055px < 4
    expect(isClickGesture(100, 100, 102, 103)).toBe(true);
  });
});
