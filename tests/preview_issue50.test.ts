import { afterEach, beforeEach, describe, expect, spyOn, test } from "bun:test";
import { AnyPic, type DecoratedPreview, type FrameStyle } from "../src/mygo";
import { EditHistory } from "../src/redaction";
import { bindPreview, closePreview, initPreview, openPreview } from "../src/preview";

// Exercise the real preview bindings with native EventTarget dispatch. Only
// browser layout and the Go IPC boundary are replaced; no DOM package or
// network is needed. The reporter's three controls keep their literal ids.
class ElementStub extends EventTarget {
  id = "";
  value = "";
  hidden = false;
  disabled = false;
  checked = false;
  complete = true;
  naturalWidth = 1000;
  naturalHeight = 1000;
  src = "";
  dataset: Record<string, string> = {};
  style = { setProperty() {} } as Record<string, unknown>;
  children: ElementStub[] = [];
  attributes = new Map<string, string>();
  classes = new Set<string>();
  classList = {
    add: (name: string) => { this.classes.add(name); },
    remove: (name: string) => { this.classes.delete(name); },
    contains: (name: string) => this.classes.has(name),
    toggle: (name: string, force: boolean) => { force ? this.classes.add(name) : this.classes.delete(name); },
  };
  pointers = new Set<number>();
  appendChild(child: ElementStub) {
    this.children.push(child);
    if (child.id) elements.set(`#${child.id}`, child);
  }
  append(...children: ElementStub[]) { children.forEach((child) => this.appendChild(child)); }
  replaceChildren(...children: ElementStub[]) { this.children = []; this.append(...children); }
  setAttribute(name: string, value: string) { this.attributes.set(name, value); }
  removeAttribute(name: string) { this.attributes.delete(name); if (name === "src") this.src = ""; }
  getBoundingClientRect() { return { left: 0, top: 0, width: 1000, height: 1000 }; }
  hasPointerCapture(id: number) { return this.pointers.has(id); }
  setPointerCapture(id: number) { this.pointers.add(id); }
  releasePointerCapture(id: number) { this.pointers.delete(id); }
  querySelectorAll() { return []; }
  closest() { return null; }
  focus() { documentStub.activeElement = this; }
}

let elements: Map<string, ElementStub>;
let documentStub: EventTarget & {
  activeElement: ElementStub | null;
  body: { children: ElementStub[] };
  querySelector(selector: string): ElementStub | null;
  querySelectorAll(): ElementStub[];
  createElement(): ElementStub;
};
const descriptors = new Map<string, PropertyDescriptor | undefined>();
const initialPreview = { image: "initial", content: { x: 0, y: 0, width: 1, height: 1 } };
type Request = { id: number; style: FrameStyle; resolve(preview: DecoratedPreview): void; reject(error: Error): void };
let requests: Request[];
let autoResolve: boolean;
let previewSpy: ReturnType<typeof spyOn<typeof AnyPic, "previewDecorated">>;
let commitSpy: ReturnType<typeof spyOn<EditHistory<FrameStyle>, "commit">>;
let photosSpy: ReturnType<typeof spyOn<typeof AnyPic, "photoBackgrounds">>;

function element(selector: string): ElementStub {
  let value = elements.get(selector);
  if (!value) { value = new ElementStub(); elements.set(selector, value); }
  return value;
}

async function settle() { for (let i = 0; i < 12; i++) await Promise.resolve(); }

function input(selector: string, value: string, event = "input") {
  const control = element(selector);
  control.value = value;
  control.dispatchEvent(new Event(event));
}

function addRedaction() {
  const layer = element("#redactionLayer");
  layer.dispatchEvent(Object.assign(new Event("pointerdown"), { button: 0, isPrimary: true, pointerId: 1, clientX: 100, clientY: 100 }));
  layer.dispatchEvent(Object.assign(new Event("pointerup"), { pointerId: 1, clientX: 400, clientY: 400 }));
}

beforeEach(async () => {
  elements = new Map();
  requests = [];
  autoResolve = true;
  documentStub = Object.assign(new EventTarget(), {
    activeElement: null as ElementStub | null,
    body: { children: [] },
    querySelector: (selector: string) => selector.startsWith("#") ? element(selector) : null,
    querySelectorAll: () => [],
    createElement: () => new ElementStub(),
  });
  for (const [name, value] of Object.entries({
    document: documentStub,
    window: Object.assign(new EventTarget(), { setTimeout: () => 0, clearTimeout() {} }),
    HTMLElement: ElementStub,
  })) {
    descriptors.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { configurable: true, value });
  }
  previewSpy = spyOn(AnyPic, "previewDecorated").mockImplementation((id, style) => {
    if (autoResolve) return Promise.resolve({ ...initialPreview, image: JSON.stringify(style) });
    return new Promise((resolve, reject) => requests.push({ id, style, resolve, reject }));
  });
  photosSpy = spyOn(AnyPic, "photoBackgrounds").mockResolvedValue([]);
  commitSpy = spyOn(EditHistory.prototype as EditHistory<FrameStyle>, "commit");
  initPreview({
    items: () => [1, 2].map((id) => ({ id, status: "ready", name: `image-${id}.png`, path: `/test/image-${id}.png`, format: "PNG", width: 1000, height: 1000, originalSize: 1024, outcome: null } as never)),
    visibleIds: () => [1, 2], demoMode: () => false, batchRunning: () => false,
    autoProcessEnabled: () => false, applySnapshot() {}, startAutoRun() {}, renderAll() {},
  });
  bindPreview();
  await openPreview(1, "beautify");
  await settle();
});

afterEach(async () => {
  closePreview();
  autoResolve = true;
  requests.forEach((request) => request.resolve(initialPreview));
  await settle();
  previewSpy.mockRestore();
  commitSpy.mockRestore();
  photosSpy.mockRestore();
  for (const [name, descriptor] of descriptors) {
    if (descriptor) Object.defineProperty(globalThis, name, descriptor);
    else Reflect.deleteProperty(globalThis, name);
  }
  descriptors.clear();
});

describe("issue50 continuous beautify controls", () => {
  test.each([
    { selector: "#beautifyColor", value: (i: number) => `#${i.toString(16).padStart(6, "0")}`, field: "backgroundColor" },
    { selector: "#beautifyPhotoBlur", value: (i: number) => String(i % 21), field: "backgroundBlur" },
    { selector: "#beautifyPhotoDim", value: (i: number) => String(i), field: "backgroundDim" },
  ] as const)("$selector: 50 input events preview live and one change adds one undo entry", async ({ selector, value, field }) => {
    element("#redactionTool").dispatchEvent(new Event("click"));
    addRedaction();
    await settle();
    const previous = JSON.parse(element("#beautifyImg").src) as FrameStyle;
    const before = commitSpy.mock.calls.length;
    for (let i = 1; i <= 50; i++) input(selector, value(i));
    expect(commitSpy.mock.calls.length - before).toBe(0);
    await settle();
    const live = JSON.parse(element("#beautifyImg").src) as FrameStyle;
    expect(String(live[field])).toBe(value(50));
    expect(live.redactions).toEqual(previous.redactions);
    input(selector, value(50), "change");
    await settle();
    expect(commitSpy.mock.calls.length - before).toBe(1);
    element("#beautifyUndo").dispatchEvent(new Event("click"));
    await settle();
    expect(JSON.parse(element("#beautifyImg").src)).toEqual(previous);
    element("#beautifyUndo").dispatchEvent(new Event("click"));
    await settle();
    expect(JSON.parse(element("#beautifyImg").src).redactions).toEqual([]);
  });

  test("a slider gesture keeps all 75 earlier redaction undo entries below the 100-entry limit", async () => {
    element("#redactionTool").dispatchEvent(new Event("click"));
    for (let i = 0; i < 75; i++) { addRedaction(); await settle(); }
    for (let i = 1; i <= 50; i++) input("#beautifyPhotoDim", String(i));
    input("#beautifyPhotoDim", "50", "change");
    await settle();
    element("#beautifyUndo").dispatchEvent(new Event("click"));
    await settle();
    expect(JSON.parse(element("#beautifyImg").src).redactions).toHaveLength(75);
    for (let remaining = 74; remaining >= 0; remaining--) {
      element("#beautifyUndo").dispatchEvent(new Event("click"));
      await settle();
      expect(JSON.parse(element("#beautifyImg").src).redactions).toHaveLength(remaining);
    }
    expect(element("#beautifyUndo").disabled).toBe(true);
  });

  test("a color picker returning to its committed value discards its preview without another undo entry", async () => {
    input("#beautifyColor", "#e7e7ea", "change");
    await settle();
    const committed = element("#beautifyImg").src;
    input("#beautifyColor", "#111111");
    await settle();
    input("#beautifyColor", "#e7e7ea", "change");
    await settle();
    expect(element("#beautifyImg").src).toBe(committed);
    element("#beautifyUndo").dispatchEvent(new Event("click"));
    await settle();
    expect(JSON.parse(element("#beautifyImg").src).background).toBe("gradient");
    expect(element("#beautifyUndo").disabled).toBe(true);
  });

  test("50 pending inputs send at most one IPC at a time and only the latest next style", async () => {
    autoResolve = false;
    const before = previewSpy.mock.calls.length;
    for (let i = 1; i <= 50; i++) input("#beautifyColor", `#${i.toString(16).padStart(6, "0")}`);
    input("#beautifyColor", "#000032", "change");
    expect(previewSpy.mock.calls.length - before).toBe(1);
    expect(requests).toHaveLength(1);
    requests[0]!.resolve({ ...initialPreview, image: "obsolete-first-frame" });
    await settle();
    expect(element("#beautifyImg").src).not.toBe("obsolete-first-frame");
    expect(requests).toHaveLength(2);
    expect(requests[1]!.style.backgroundColor).toBe("#000032");
    requests[1]!.resolve({ ...initialPreview, image: "latest-frame" });
    await settle();
    expect(element("#beautifyImg").src).toBe("latest-frame");
    expect(element("#beautifyLoading").hidden).toBe(true);
    expect(previewSpy.mock.calls.length - before).toBe(2);
  });

  test("undo to a cached style discards pending inputs and rejects an obsolete result", async () => {
    const original = element("#beautifyImg").src;
    autoResolve = false;
    input("#beautifyColor", "#111111");
    input("#beautifyColor", "#222222");
    input("#beautifyColor", "#222222", "change");
    element("#beautifyUndo").dispatchEvent(new Event("click"));
    await settle();
    expect(element("#beautifyImg").src).toBe(original);
    requests[0]!.resolve({ ...initialPreview, image: "stale-unredacted-frame" });
    await settle();
    expect(element("#beautifyImg").src).toBe(original);
    expect(requests).toHaveLength(1);
  });

  test("an obsolete render failure releases the single lane to the latest waiting style", async () => {
    autoResolve = false;
    input("#beautifyColor", "#111111");
    input("#beautifyColor", "#222222");
    expect(requests).toHaveLength(1);
    requests[0]!.reject(new Error("superseded frame failed"));
    await settle();
    expect(requests).toHaveLength(2);
    expect(requests[1]!.style.backgroundColor).toBe("#222222");
    expect(element("#toasts").children).toHaveLength(0);
    requests[1]!.resolve({ ...initialPreview, image: "recovered-latest-frame" });
    await settle();
    expect(element("#beautifyImg").src).toBe("recovered-latest-frame");
  });

  test("closing cancels the pending style and hides stale errors", async () => {
    autoResolve = false;
    input("#beautifyColor", "#111111");
    input("#beautifyColor", "#222222");
    closePreview();
    requests[0]!.reject(new Error("obsolete preview failed"));
    await settle();
    expect(requests).toHaveLength(1);
    expect(element("#beautifyImg").src).toBe("");
    expect(element("#toasts").children).toHaveLength(0);
  });

  test("switching pictures waits for the old IPC, discards its pixels, and renders the new picture", async () => {
    autoResolve = false;
    input("#beautifyColor", "#111111");
    input("#beautifyColor", "#222222");
    await openPreview(2, "beautify");
    expect(requests).toHaveLength(1);
    requests[0]!.resolve({ ...initialPreview, image: "wrong-picture" });
    await settle();
    expect(requests).toHaveLength(2);
    expect(requests[1]!.id).toBe(2);
    expect(requests[1]!.style.backgroundColor).toBe("#e7e7ea");
    expect(element("#beautifyImg").src).not.toBe("wrong-picture");
    requests[1]!.resolve({ ...initialPreview, image: "new-picture" });
    await settle();
    expect(element("#beautifyImg").src).toBe("new-picture");
  });
});
