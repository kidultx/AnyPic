import type { RedactionRect } from "./mygo";
import { redactionBlockSize } from "./redaction-block-size";

export interface Viewport {
  left: number;
  top: number;
  width: number;
  height: number;
}

export interface Point { x: number; y: number }

/* Go supplies the oriented source's position inside its rendered canvas.
   Only object-fit's letterboxing belongs to the browser; frame padding,
   ratio and preview rounding stay in the backend's geometry. */
export function sourceViewport(
  stage: Readonly<Viewport>,
  image: Readonly<{ width: number; height: number }>,
  content: Readonly<RedactionRect>,
): Viewport | null {
  if (![stage.left, stage.top, stage.width, stage.height, image.width, image.height,
    content.x, content.y, content.width, content.height].every(Number.isFinite)
    || Math.min(stage.width, stage.height, image.width, image.height, content.width, content.height) <= 0) return null;
  const scale = Math.min(stage.width / image.width, stage.height / image.height);
  const width = image.width * scale, height = image.height * scale;
  return {
    left: stage.left + (stage.width - width) / 2 + content.x * width,
    top: stage.top + (stage.height - height) / 2 + content.y * height,
    width: content.width * width,
    height: content.height * height,
  };
}

/* A drag must begin inside the source. Once captured, its other end may
   leave the source and is clipped rather than losing the whole selection. */
export function pointOnSource(point: Readonly<Point>, viewport: Readonly<Viewport>, clip = false): Point | null {
  if (![point.x, point.y, viewport.left, viewport.top, viewport.width, viewport.height].every(Number.isFinite)
    || viewport.width <= 0 || viewport.height <= 0) return null;
  const x = (point.x - viewport.left) / viewport.width;
  const y = (point.y - viewport.top) / viewport.height;
  if (!clip && (x < 0 || x > 1 || y < 0 || y > 1)) return null;
  return { x: Math.max(0, Math.min(1, x)), y: Math.max(0, Math.min(1, y)) };
}

export function rectangleFromDrag(start: Readonly<Point>, end: Readonly<Point>): RedactionRect | null {
  if (![start.x, start.y, end.x, end.y].every(Number.isFinite)) return null;
  const x = Math.min(start.x, end.x), y = Math.min(start.y, end.y);
  const width = Math.abs(end.x - start.x), height = Math.abs(end.y - start.y);
  return width > 0 && height > 0 ? { x, y, width, height } : null;
}

/* Styles and their rectangle arrays are values. No returned state can
   mutate either stack, and a new action after undo discards the old future. */
export class EditHistory<T> {
  private value: T;
  private past: T[] = [];
  private future: T[] = [];

  constructor(initial: T, private readonly limit = 100) {
    this.value = structuredClone(initial);
  }

  get current(): T { return structuredClone(this.value); }
  get canUndo(): boolean { return this.past.length > 0; }
  get canRedo(): boolean { return this.future.length > 0; }

  commit(next: T): boolean {
    if (JSON.stringify(next) === JSON.stringify(this.value)) return false;
    this.past.push(this.value);
    if (this.past.length > this.limit) this.past.shift();
    this.value = structuredClone(next);
    this.future = [];
    return true;
  }

  undo(): T | null {
    const previous = this.past.pop();
    if (previous === undefined) return null;
    this.future.push(this.value);
    this.value = previous;
    return this.current;
  }

  redo(): T | null {
    const next = this.future.pop();
    if (next === undefined) return null;
    this.past.push(this.value);
    this.value = next;
    return this.current;
  }

  reset(initial: T): void {
    this.value = structuredClone(initial);
    this.past = [];
    this.future = [];
  }
}

/* The browser demo has no Go renderer. Pixelate only its existing thumb,
   with Go's generated source-size formula and alpha-aware averaging; real
   previews and exported files are always rendered in Go. */
function pixelBoundary(value: number): number {
  const nearest = Math.round(value);
  return Math.abs(value - nearest) < 1e-9 ? nearest : value;
}

export function mosaicPixels(
  source: Uint8ClampedArray,
  width: number,
  height: number,
  rectangles: readonly Readonly<RedactionRect>[],
): Uint8ClampedArray {
  const result = source.slice();
  const blockSize = redactionBlockSize(width, height);
  for (const rect of rectangles) {
    if (![rect.x, rect.y, rect.width, rect.height].every(Number.isFinite) || rect.width <= 0 || rect.height <= 0) continue;
    const x0 = Math.max(0, Math.min(width, Math.floor(pixelBoundary(rect.x * width))));
    const y0 = Math.max(0, Math.min(height, Math.floor(pixelBoundary(rect.y * height))));
    const x1 = Math.max(0, Math.min(width, Math.ceil(pixelBoundary((rect.x + rect.width) * width))));
    const y1 = Math.max(0, Math.min(height, Math.ceil(pixelBoundary((rect.y + rect.height) * height))));
    for (let by = y0; by < y1; by += blockSize) {
      for (let bx = x0; bx < x1; bx += blockSize) {
        const right = Math.min(x1, bx + blockSize), bottom = Math.min(y1, by + blockSize);
        let r = 0, g = 0, b = 0, a = 0;
        for (let y = by; y < bottom; y++) {
          for (let x = bx; x < right; x++) {
            const i = (y * width + x) * 4, alpha = source[i + 3]!;
            r += source[i]! * alpha; g += source[i + 1]! * alpha; b += source[i + 2]! * alpha; a += alpha;
          }
        }
        const count = (right - bx) * (bottom - by);
        // Alpha can carry sensitive glyphs too. Average it along with the
        // premultiplied colour, rather than retaining the source silhouette.
        const pixel = [a ? r / a : 0, a ? g / a : 0, a ? b / a : 0, Math.round(a / count)];
        for (let y = by; y < bottom; y++) {
          for (let x = bx; x < right; x++) {
            const i = (y * width + x) * 4;
            result.set(pixel, i);
          }
        }
      }
    }
  }
  return result;
}
