import type { TopoKind } from "../protocol/types";

/** Standard CAD camera view presets keeping `+Z` as world up. */
export type ViewPreset =
  | "Iso"
  | "Front"
  | "Back"
  | "Top"
  | "Bottom"
  | "Right"
  | "Left"
  | "Fit";

/** Decoded GPU Color-ID picking hit inside the viewport. */
export interface PickHit {
  bodySlot: number;
  isEdge: boolean;
  subIndex: number;
  kind: TopoKind;
}

/** Maximum encodable sorted body slot index (`0..=62`). */
export const MAX_PICK_BODY_SLOT = 62;

/** Maximum encodable 17-bit topological sub-entity index (`0..=131071`). */
export const MAX_PICK_SUB_INDEX = 0x1ffff;

/**
 * Encodes `(bodySlot, isEdge, subIndex)` into a non-zero 24-bit RGB triplet.
 *
 * `(bodySlot + 1)` occupies the top 6 bits (`1..=63`), guaranteeing `R >= 4` and
 * reserving `(0, 0, 0)` strictly for empty background pixels.
 */
export function encodePickColor(
  bodySlot: number,
  isEdge: boolean,
  subIndex: number,
): [number, number, number] {
  if (
    !Number.isInteger(bodySlot) ||
    bodySlot < 0 ||
    bodySlot > MAX_PICK_BODY_SLOT
  ) {
    throw new RangeError(
      `bodySlot must be an integer in 0..=${MAX_PICK_BODY_SLOT}, got ${bodySlot}`,
    );
  }
  if (
    !Number.isInteger(subIndex) ||
    subIndex < 0 ||
    subIndex > MAX_PICK_SUB_INDEX
  ) {
    throw new RangeError(
      `subIndex must be an integer in 0..=${MAX_PICK_SUB_INDEX}, got ${subIndex}`,
    );
  }

  const val = ((bodySlot + 1) << 18) | ((isEdge ? 1 : 0) << 17) | subIndex;
  return [(val >> 16) & 0xff, (val >> 8) & 0xff, val & 0xff];
}

/**
 * Decodes an 8-bit RGB Color-ID pixel into a {@link PickHit}, or `null` for
 * `(0, 0, 0)` background / invalid unbiased pixels.
 */
export function decodePickColor(r: number, g: number, b: number): PickHit | null {
  const rb = r & 0xff;
  const gb = g & 0xff;
  const bb = b & 0xff;
  if ((rb | gb | bb) === 0) {
    return null;
  }

  const val = (rb << 16) | (gb << 8) | bb;
  const bodySlot = ((val >> 18) & 0x3f) - 1;
  if (bodySlot < 0) {
    return null;
  }

  const isEdge = ((val >> 17) & 1) === 1;
  const subIndex = val & MAX_PICK_SUB_INDEX;
  return {
    bodySlot,
    isEdge,
    subIndex,
    kind: isEdge ? "Edge" : "Face",
  };
}

/**
 * Samples a `(2 * radiusPx + 1)²` (default `7×7`) window in `pixels` centered at
 * `(centerX, centerY)`, prioritizing B-Rep edges by smallest squared pixel distance
 * before falling back to the center face hit.
 *
 * Expects `pixels` in RGBA row-major layout where pixel `(x, y)` (`0 <= x < width`,
 * `0 <= y < height`) starts at byte offset `(y * width + x) * 4`.
 */
export function samplePickWindow(
  pixels: Uint8Array,
  width: number,
  height: number,
  centerX: number,
  centerY: number,
  radiusPx = 3,
): PickHit | null {
  if (width <= 0 || height <= 0 || radiusPx < 0) {
    return null;
  }

  const cx = Math.round(centerX);
  const cy = Math.round(centerY);
  const radius = Math.floor(radiusPx);

  const minX = Math.max(0, cx - radius);
  const maxX = Math.min(width - 1, cx + radius);
  const minY = Math.max(0, cy - radius);
  const maxY = Math.min(height - 1, cy + radius);

  let bestEdge: PickHit | null = null;
  let bestDistSq = Number.POSITIVE_INFINITY;

  for (let y = minY; y <= maxY; y++) {
    for (let x = minX; x <= maxX; x++) {
      const offset = (y * width + x) * 4;
      if (offset + 2 >= pixels.length) {
        continue;
      }
      const hit = decodePickColor(
        pixels[offset],
        pixels[offset + 1],
        pixels[offset + 2],
      );
      if (hit !== null && hit.isEdge) {
        const dx = x - cx;
        const dy = y - cy;
        const distSq = dx * dx + dy * dy;
        if (bestEdge === null || distSq < bestDistSq) {
          bestEdge = hit;
          bestDistSq = distSq;
        }
      }
    }
  }

  if (bestEdge !== null) {
    return bestEdge;
  }

  if (cx < 0 || cx >= width || cy < 0 || cy >= height) {
    return null;
  }

  const centerOffset = (cy * width + cx) * 4;
  if (centerOffset + 2 >= pixels.length) {
    return null;
  }
  return decodePickColor(
    pixels[centerOffset],
    pixels[centerOffset + 1],
    pixels[centerOffset + 2],
  );
}

/**
 * Returns `true` only when pointer travel between `pointerdown` and `pointerup`
 * is strictly below `thresholdPx` (`4px` by default), preventing orbit drags from
 * triggering entity picking.
 */
export function isClickGesture(
  downX: number,
  downY: number,
  upX: number,
  upY: number,
  thresholdPx = 4,
): boolean {
  return Math.hypot(upX - downX, upY - downY) < thresholdPx;
}
