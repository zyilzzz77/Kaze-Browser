import { describe, expect, test } from "vitest";
import {
  LENS_PRESETS,
  buildRimProfile,
  computeLensBuffers,
  quantizePx,
  roundedRectSdf,
  snellOffset,
  squircleHeight,
} from "../liquid-glass-lens";

describe("liquid-glass-lens optics (tomacco/amazing-glass MIT model)", () => {
  test("squircle height is monotonic from 0 at edge to 1 at flat interior", () => {
    expect(squircleHeight(0)).toBe(0);
    expect(squircleHeight(1)).toBe(1);
    expect(squircleHeight(0.25)).toBeGreaterThan(0.5);
    expect(squircleHeight(0.75)).toBeGreaterThan(squircleHeight(0.25));
  });

  test("snell offset peaks near outer edge and is strictly 0 in the flat interior", () => {
    const nearEdge = snellOffset(0.05, 16, 18, 1.5);
    const midBezel = snellOffset(0.5, 16, 18, 1.5);
    const interior = snellOffset(1.0, 16, 18, 1.5);
    expect(nearEdge).toBeGreaterThan(midBezel);
    expect(midBezel).toBeGreaterThan(0);
    expect(interior).toBe(0);
  });

  test("roundedRectSdf matches circular corner arcs with unit outward normals", () => {
    const center = roundedRectSdf(0, 0, 50, 20, 20);
    expect(center.d).toBe(-20);
    const rightEdge = roundedRectSdf(50, 0, 50, 20, 20);
    expect(rightEdge.d).toBeCloseTo(0, 5);
    expect(rightEdge.nx).toBe(1);
    expect(rightEdge.ny).toBe(0);
  });

  test("computeLensBuffers keeps interior strictly neutral rgb(128, 128, 128) for sharp text", () => {
    const w = 160;
    const h = 44;
    const { disp, spec, scale } = computeLensBuffers(w, h, 22, LENS_PRESETS.balanced);
    expect(scale).toBeGreaterThan(5);
    const cx = Math.floor(w / 2);
    const cy = Math.floor(h / 2);
    const idx = (cy * w + cx) * 4;
    expect(disp[idx]).toBe(128);
    expect(disp[idx + 1]).toBe(128);
    expect(disp[idx + 2]).toBe(128);
    expect(disp[idx + 3]).toBe(255);
    // Rim pixels near top-left should have non-zero specular highlight alpha.
    const topLeftIdx = (2 * w + 20) * 4;
    expect(spec[topLeftIdx + 3]).toBeGreaterThan(0);
  });

  test("quantizePx rounds to even positive integers and rimProfile interpolates cleanly", () => {
    expect(quantizePx(1)).toBe(2);
    expect(quantizePx(45)).toBe(46);
    const profile = buildRimProfile(16, 18, 1.5);
    expect(profile.at(0)).toBe(0);
    expect(profile.at(16)).toBe(0);
    expect(profile.at(2)).toBeGreaterThan(0);
  });
});
