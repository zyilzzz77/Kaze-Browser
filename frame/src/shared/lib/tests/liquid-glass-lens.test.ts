import { describe, expect, test } from "vitest";
import {
  HERO_LENS_PRESETS,
  LENS_PRESETS,
  SHEET_LENS_PRESETS,
  SIDEBAR_LENS_PRESETS,
  buildRimProfile,
  computeLensBuffers,
  quantizePx,
  resolveLensParams,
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

  test("HERO_LENS_PRESETS sharpens concave lensing while keeping pill interior strictly neutral", () => {
    const hero = HERO_LENS_PRESETS.balanced;
    expect(hero.blur).toBeLessThanOrEqual(6);
    expect(hero.depth).toBeGreaterThanOrEqual(1.38);
    expect(hero.dispersion).toBeGreaterThanOrEqual(0.034);
    expect(hero.ior).toBe(1.5);

    const w = 220;
    const h = 48;
    const { disp, spec, scale } = computeLensBuffers(w, h, 24, hero);
    expect(scale).toBeGreaterThan(LENS_PRESETS.balanced.depth * 5);
    const centerIdx = (Math.floor(h / 2) * w + Math.floor(w / 2)) * 4;
    expect([
      disp[centerIdx],
      disp[centerIdx + 1],
      disp[centerIdx + 2],
      disp[centerIdx + 3],
    ]).toEqual([128, 128, 128, 255]);
    // Outer bezel pixel near top edge must exhibit non-neutral Snell bending & specular rim.
    const rimIdx = (2 * w + Math.floor(w / 2)) * 4;
    expect(disp[rimIdx + 1]).not.toBe(128);
    expect(spec[rimIdx + 3]).toBeGreaterThan(0);
  });

  test("SHEET_LENS_PRESETS caps bezel <= 18px so top/bottom suggestion rows stay undistorted", () => {
    const sheet = resolveLensParams("balanced", "sheet", 18);
    expect(sheet.maxBezel).toBeLessThanOrEqual(18);
    expect(SHEET_LENS_PRESETS.balanced.maxBezel).toBeLessThanOrEqual(18);

    const w = 560;
    const h = 240;
    const { disp } = computeLensBuffers(w, h, 22, sheet);
    // Outer bezel pixel (y = 3) refracts vertically.
    const outerIdx = (3 * w + Math.floor(w / 2)) * 4;
    expect(disp[outerIdx + 1]).not.toBe(128);
    // Interior pixels at y = 20 and y = h - 20 (where first/last suggestion text sits) are 100% neutral.
    const topRowIdx = (20 * w + Math.floor(w / 2)) * 4;
    const bottomRowIdx = ((h - 20) * w + Math.floor(w / 2)) * 4;
    expect([disp[topRowIdx], disp[topRowIdx + 1]]).toEqual([128, 128]);
    expect([disp[bottomRowIdx], disp[bottomRowIdx + 1]]).toEqual([128, 128]);
  });

  test("SIDEBAR_LENS_PRESETS renders half-res maps with <= 18px bezel and neutral text interior", () => {
    const sidebar = resolveLensParams("balanced", "sidebar", 18);
    expect(sidebar.resolutionScale).toBe(0.5);
    expect(sidebar.blur).toBe(6);
    expect(sidebar.depth).toBe(1.38);
    expect(sidebar.dispersion).toBe(0.032);
    expect(sidebar.maxBezel).toBeLessThanOrEqual(18);
    expect(SIDEBAR_LENS_PRESETS.balanced.ior).toBe(1.5);

    const w = 260;
    const h = 1000;
    const { disp, spec, mapWidth, mapHeight, scale } = computeLensBuffers(w, h, 12, sidebar);
    expect(mapWidth).toBe(130);
    expect(mapHeight).toBe(500);
    expect(scale).toBeGreaterThan(5);
    // Center interior is strictly neutral rgb(128, 128, 128, 255).
    const centerIdx = (Math.floor(mapHeight / 2) * mapWidth + Math.floor(mapWidth / 2)) * 4;
    expect([
      disp[centerIdx],
      disp[centerIdx + 1],
      disp[centerIdx + 2],
      disp[centerIdx + 3],
    ]).toEqual([128, 128, 128, 255]);
    // Interior at CSS x = 20 (map x = 10) is past maxBezel 18px -> strictly neutral.
    const innerEdgeIdx = (Math.floor(mapHeight / 2) * mapWidth + 10) * 4;
    expect([disp[innerEdgeIdx], disp[innerEdgeIdx + 1]]).toEqual([128, 128]);
    // Outer bezel at CSS x = 3 (map x = 1) has active horizontal Snell bending + specular rim.
    const outerEdgeIdx = (Math.floor(mapHeight / 2) * mapWidth + 1) * 4;
    expect(disp[outerEdgeIdx]).not.toBe(128);
    expect(spec[outerEdgeIdx + 3]).toBeGreaterThan(0);
  });
});
