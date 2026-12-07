import { describe, expect, test } from "bun:test";
import { EditHistory, mosaicPixels, pointOnSource, rectangleFromDrag, sourceViewport } from "../src/redaction";
import { redactionBlockSize } from "../src/redaction-block-size";

describe("issue50 source-coordinate redaction", () => {
  test("the backend content rectangle excludes decorations and contain letterboxing", () => {
    const source = sourceViewport(
      { left: 100, top: 40, width: 600, height: 400 },
      { width: 1000, height: 1000 },
      { x: 0.1, y: 0.2, width: 0.8, height: 0.6 },
    )!;
    expect(source).toEqual({ left: 240, top: 120, width: 320, height: 240 });
    expect(pointOnSource({ x: 400, y: 240 }, source)).toEqual({ x: 0.5, y: 0.5 });
    expect(pointOnSource({ x: 210, y: 80 }, source)).toBeNull();
    expect(pointOnSource({ x: 200, y: 500 }, source, true)).toEqual({ x: 0, y: 1 });
  });

  test("window size and framed canvas ratio do not change stored source coordinates", () => {
    for (const [stage, image, content] of [
      [{ left: 0, top: 0, width: 400, height: 300 }, { width: 1400, height: 900 }, { x: 0.1, y: 0.2, width: 0.8, height: 0.6 }],
      [{ left: 120, top: 40, width: 700, height: 420 }, { width: 1000, height: 1400 }, { x: 0.2, y: 0.3, width: 0.6, height: 0.4 }],
    ] as const) {
      const source = sourceViewport(stage, image, content)!;
      const point = pointOnSource({ x: source.left + source.width * 0.25, y: source.top + source.height * 0.75 }, source)!;
      expect(point.x).toBeCloseTo(0.25);
      expect(point.y).toBeCloseTo(0.75);
    }
  });

  test("reverse drags produce the same rectangle, while canceled or zero-area drags add nothing", () => {
    const start = { x: 0.25, y: 0.25 };
    const end = { x: 0.75, y: 0.5 };
    const rect = { x: 0.25, y: 0.25, width: 0.5, height: 0.25 };
    expect(rectangleFromDrag(start, end)).toEqual(rect);
    expect(rectangleFromDrag(end, start)).toEqual(rect);
    expect(rectangleFromDrag(start, start)).toBeNull();
    expect(rectangleFromDrag(start, { x: 0.25, y: 0.9 })).toBeNull();
    expect(rectangleFromDrag(start, { x: Number.NaN, y: 0.5 })).toBeNull();
  });
});

describe("issue50 beautify history", () => {
  const first = { x: 0.1, y: 0.2, width: 0.3, height: 0.4 };
  const second = { x: 0.5, y: 0.5, width: 0.2, height: 0.2 };

  test("multiple rectangles, deleting one, knobs and reset all participate in undo and redo", () => {
    const initial = { background: "gradient", redactions: [] as typeof first[] };
    const history = new EditHistory(initial);
    history.commit({ ...initial, redactions: [first] });
    history.commit({ background: "solid", redactions: [first, second] });
    history.commit({ background: "solid", redactions: [second] });
    expect(history.undo()).toEqual({ background: "solid", redactions: [first, second] });
    expect(history.redo()).toEqual({ background: "solid", redactions: [second] });
    history.commit(initial);
    expect(history.undo()).toEqual({ background: "solid", redactions: [second] });
    expect(history.undo()).toEqual({ background: "solid", redactions: [first, second] });
    expect(history.undo()).toEqual({ background: "gradient", redactions: [first] });
    expect(history.undo()).toEqual(initial);
    expect(history.undo()).toBeNull();
  });

  test("history snapshots cannot share mutable rectangle arrays, and a new edit clears redo", () => {
    const initial = { redactions: [{ ...first }] };
    const history = new EditHistory(initial);
    initial.redactions[0]!.x = 0.9;
    expect(history.current.redactions[0]!.x).toBe(0.1);
    const next = history.current;
    next.redactions.push(second);
    history.commit(next);
    next.redactions[0]!.y = 0.9;
    const undo = history.undo()!;
    undo.redactions[0]!.width = 0.9;
    expect(history.current.redactions[0]!.width).toBe(0.3);
    history.commit({ redactions: [] });
    expect(history.canRedo).toBe(false);
    expect(history.redo()).toBeNull();
  });

  test("opening another picture resets both stacks, and no-op edits do not create history", () => {
    const history = new EditHistory({ redactions: [] as typeof first[] });
    expect(history.commit(history.current)).toBe(false);
    history.commit({ redactions: [second] });
    history.reset({ redactions: [] });
    expect(history.canUndo).toBe(false);
    expect(history.canRedo).toBe(false);
  });
});

describe("issue50 browser demo mosaic pixels", () => {
  test.each([
    [120, 96, 12], [940, 640, 14], [562, 2000, 12], [563, 2000, 13],
    [1920, 1080, 24], [2400, 1600, 36], [1600, 2400, 36],
    [3840, 2160, 48], [4000, 3000, 67], [1, 4000, 12],
  ])("Go-generated block size for %dx%d is %d", (width, height, expected) => {
    expect(redactionBlockSize(width, height)).toBe(expected);
  });

  test("a 2400x1600 demo removes sub-glyph contrast within every 36px cell", () => {
    const width = 2400, height = 1600;
    const source = new Uint8ClampedArray(width * height * 4).fill(255);
    const x0 = 108, y0 = 180, x1 = 180, y1 = 252;
    // 12px strokes distinguish the old grid from 36px glyph-size blocks.
    for (let y = y0; y < y1; y++) {
      for (let x = x0; x < x1; x++) {
        const shade = Math.floor((x - x0) / 12) % 2 ? 255 : 0;
        source.set([shade, shade, shade, 255], (y * width + x) * 4);
      }
    }
    const original = source.slice();
    const result = mosaicPixels(source, width, height, [{
      x: x0 / width, y: y0 / height, width: (x1 - x0) / width, height: (y1 - y0) / height,
    }]);
    for (let by = y0; by < y1; by += 36) {
      for (let bx = x0; bx < x1; bx += 36) {
        const shades = new Set<number>();
        for (let y = by; y < by + 36; y++) {
          for (let x = bx; x < bx + 36; x++) shades.add(result[(y * width + x) * 4]!);
        }
        // One shade means zero intra-cell variance and zero entropy. The
        // old 12px implementation leaves both black and white strokes.
        expect(shades.size).toBe(1);
      }
    }
    expect(source).toEqual(original);
    for (const [x, y] of [[x0 - 1, y0], [x1, y1 - 1], [0, 0]]) {
      const i = (y! * width + x!) * 4;
      expect(result.slice(i, i + 4)).toEqual(original.slice(i, i + 4));
    }
  });

  test.each([
    { edge: "exact", rect: { x: 0.25, y: 0.25, width: 0.5, height: 0.5 } },
    { edge: "pointer roundoff", rect: { x: 0.25 - 1e-15, y: 0.25 - 1e-15, width: 0.5 + 2e-15, height: 0.5 + 2e-15 } },
  ])("$edge edges: inside is pixelated, outside and source stay byte-identical", ({ rect }) => {
    const width = 8, height = 8;
    const source = new Uint8ClampedArray(width * height * 4);
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) {
        const i = (y * width + x) * 4;
        source.set([((x + y) % 2) * 255, 30, 200, 255], i);
      }
    }
    const original = source.slice();
    const result = mosaicPixels(source, width, height, [rect]);
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) {
        const i = (y * width + x) * 4;
        if (x >= 2 && x < 6 && y >= 2 && y < 6) expect(result[i]).not.toBe(original[i]);
        else expect(result.slice(i, i + 4)).toEqual(original.slice(i, i + 4));
      }
    }
    expect(source).toEqual(original);
  });

  test("transparency does not acquire a black or white matte", () => {
    const source = new Uint8ClampedArray([255, 0, 0, 128, 0, 255, 0, 255, 0, 0, 255, 0]);
    const result = mosaicPixels(source, 3, 1, [{ x: 0, y: 0, width: 1, height: 1 }]);
    expect([...result]).toEqual([85, 170, 0, 128, 85, 170, 0, 128, 85, 170, 0, 128]);
  });

  test("alpha-only detail is redacted inside the region while outside bytes and the source stay unchanged", () => {
    const width = 8, height = 8;
    const source = new Uint8ClampedArray(width * height * 4);
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) {
        source.set([255, 255, 255, ((x + y) % 2) * 255], (y * width + x) * 4);
      }
    }
    const original = source.slice();
    const result = mosaicPixels(source, width, height, [{ x: 0.25, y: 0.25, width: 0.5, height: 0.5 }]);
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) {
        const i = (y * width + x) * 4;
        if (x >= 2 && x < 6 && y >= 2 && y < 6) expect([...result.slice(i, i + 4)]).toEqual([255, 255, 255, 128]);
        else expect(result.slice(i, i + 4)).toEqual(original.slice(i, i + 4));
      }
    }
    expect(source).toEqual(original);
  });

  test("a fully transparent block stays transparent without a black or white matte", () => {
    const source = new Uint8ClampedArray([255, 77, 0, 0, 23, 200, 155, 0]);
    const original = source.slice();
    const result = mosaicPixels(source, 2, 1, [{ x: 0, y: 0, width: 1, height: 1 }]);
    expect([...result]).toEqual([0, 0, 0, 0, 0, 0, 0, 0]);
    expect(source).toEqual(original);
  });
});
