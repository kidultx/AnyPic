import { afterEach, beforeEach, describe, expect, spyOn, test } from "bun:test";
import { readFileSync } from "node:fs";
import { AnyPic, type Settings } from "../src/mygo";
import { messagesIn } from "../src/locales";
import { defaultPresets } from "../src/presets";
import { emptyWatchStatus, initWatchFolder, renderWatchFolder, updateWatchStatus, watchStatusText } from "../src/watch-folder";
import * as ui from "../src/ui";

describe("issue 53 watched-folder status", () => {
  test.each(["zh-Hans", "en"] as const)("%s separates saved results, pending work, capacity and errors", (locale) => {
    const messages = messagesIn(locale);
    const status = { ...emptyWatchStatus(), state: "watching", folder: "/screenshots", processed: 3, pending: 2, overflow: 4, skipped: 1, failed: 1 };
    const text = watchStatusText(status, messages);
    for (const part of [messages.watchListening(status.folder), messages.watchProcessed(3), messages.watchPending(2), messages.watchOverflow(4), messages.watchSkipped(1), messages.watchFailed(1)]) {
      expect(text.includes(part)).toBe(true);
    }
    expect(watchStatusText({ ...status, state: "error", errorKind: "output", error: "permission denied" }, messages).includes(messages.watchOutputUnavailable("permission denied"))).toBe(true);
    expect(watchStatusText({ ...status, state: "error", errorKind: "input", error: "missing" }, messages).includes(messages.watchInputUnavailable("missing"))).toBe(true);
    expect(watchStatusText(emptyWatchStatus(), messages)).toBe(messages.watchOff());
  });
});

class ElementStub extends EventTarget {
  checked = false;
  disabled = false;
  hidden = false;
  textContent = "";
  title = "";
  classes = new Set<string>();
  classList = { toggle: (name: string, on: boolean) => { if (on) this.classes.add(name); else this.classes.delete(name); } };
}

function initialSettings(): Settings {
  return {
    format: "auto", quality: 82, maxDimension: 0, targetSize: 0, suffix: "-anypic",
    outputMode: "alongside", outputFolder: "", theme: "system", language: "en", autoProcess: "off",
    screenshotShortcut: "Control+Alt+S", screenshotClipboard: "on", screenshotPipeline: "off",
    screenshotTool: "anypic", hideDockWhenTray: "on", openAtLogin: "off", presets: defaultPresets(), activePreset: "",
    watchFolder: "off", watchFolderPath: "", watchRecursive: "off", watchOutputFolder: "",
  };
}

describe("issue 53 real preference bindings", () => {
  const ids = ["watchToggle", "watchRecursiveToggle", "watchChooseFolder", "watchChooseOutput", "watchResetOutput", "watchFolderPath", "watchOutputPath", "watchDemoNote", "watchStatus", "watchIndicator"];
  let elements: Map<string, ElementStub>;
  let settings: Settings;
  let demo: boolean;
  let writes: Partial<Settings>[];
  let documentBefore: PropertyDescriptor | undefined;
  let toast: ReturnType<typeof spyOn<typeof ui, "showToast">>;

  beforeEach(() => {
    settings = initialSettings();
    demo = false;
    writes = [];
    elements = new Map(ids.map((id) => [id, new ElementStub()]));
    documentBefore = Object.getOwnPropertyDescriptor(globalThis, "document");
    Object.defineProperty(globalThis, "document", { configurable: true, value: { querySelector: (selector: string) => elements.get(selector.slice(1)) ?? null } });
    toast = spyOn(ui, "showToast").mockImplementation(() => {});
    initWatchFolder({
      settings: () => settings, demo: () => demo,
      save: async (patch) => { writes.push(patch); settings = { ...settings, ...patch }; return settings; },
      stopped: () => { settings = { ...settings, watchFolder: "off" }; },
    });
    updateWatchStatus(emptyWatchStatus(), false);
  });

  afterEach(() => {
    toast.mockRestore();
    if (documentBefore) Object.defineProperty(globalThis, "document", documentBefore);
    else Reflect.deleteProperty(globalThis, "document");
  });

  test("directory choice precedes enabling, and cancel preserves settings", async () => {
    const picker = spyOn(AnyPic, "chooseWatchFolder").mockResolvedValue("/screenshots");
    try {
      renderWatchFolder();
      expect(elements.get("watchToggle")!.disabled).toBe(true);
      elements.get("watchChooseFolder")!.dispatchEvent(new Event("click"));
      await Promise.resolve();
      await Promise.resolve();
      renderWatchFolder();
      expect(settings.watchFolderPath).toBe("/screenshots");
      expect(settings.watchFolder).toBe("off");
      expect(elements.get("watchToggle")!.disabled).toBe(false);
      picker.mockResolvedValue("");
      elements.get("watchChooseFolder")!.dispatchEvent(new Event("click"));
      await Promise.resolve();
      expect(writes).toHaveLength(1);
    } finally {
      picker.mockRestore();
    }
  });

  test("switches and clearing the optional output save only their own fields", async () => {
    settings.watchFolderPath = "/screenshots";
    settings.watchOutputFolder = "/exports";
    const toggle = elements.get("watchToggle")!;
    toggle.checked = true;
    toggle.dispatchEvent(new Event("change"));
    const recursive = elements.get("watchRecursiveToggle")!;
    recursive.checked = true;
    recursive.dispatchEvent(new Event("change"));
    elements.get("watchResetOutput")!.dispatchEvent(new Event("click"));
    await Promise.resolve();
    expect(writes).toEqual([{ watchFolder: "on" }, { watchRecursive: "on" }, { watchOutputFolder: "" }]);
    expect(settings.quality).toBe(82);
    expect(settings.autoProcess).toBe("off");
  });

  test("error switches off and capacity is reported once while it persists", () => {
    settings.watchFolder = "on";
    settings.watchFolderPath = "/screenshots";
    const status = { ...emptyWatchStatus(), state: "watching", folder: "/screenshots", overflow: 2 };
    updateWatchStatus(status);
    updateWatchStatus(status);
    expect(toast).toHaveBeenCalledTimes(1);
    expect(elements.get("watchStatus")!.textContent).toContain("500");
    updateWatchStatus({ ...status, state: "error", errorKind: "input", error: "missing" });
    expect(settings.watchFolder).toBe("off");
    expect(elements.get("watchToggle")!.checked).toBe(false);
    expect(elements.get("watchIndicator")!.hidden).toBe(false);
    expect(elements.get("watchStatus")!.classes.has("watch-error")).toBe(true);
  });

  test("browser demo disables filesystem actions and explains the limitation", () => {
    demo = true;
    renderWatchFolder();
    for (const id of ["watchToggle", "watchRecursiveToggle", "watchChooseFolder", "watchChooseOutput"]) {
      expect(elements.get(id)!.disabled).toBe(true);
    }
    expect(elements.get("watchDemoNote")!.hidden).toBe(false);
    expect(elements.get("watchStatus")!.hidden).toBe(true);
    expect(elements.get("watchStatus")!.textContent).toBe("");
    expect(elements.get("watchIndicator")!.hidden).toBe(true);
    expect(writes).toHaveLength(0);
  });

  test("a delayed error from the previous directory cannot switch the new one off", () => {
    settings.watchFolder = "on";
    settings.watchFolderPath = "/new-screenshots";
    updateWatchStatus({ ...emptyWatchStatus(), state: "error", folder: "/old-screenshots", errorKind: "output", error: "old output unavailable" });
    expect(settings.watchFolder).toBe("on");
    expect(elements.get("watchToggle")!.checked).toBe(true);
  });
});

test("issue 53 preference controls are catalog-backed and expose live status", () => {
  const markup = readFileSync(new URL("../index.html", import.meta.url), "utf8");
  expect(markup).toContain('id="watchSection"');
  expect(markup).toContain('data-i18n="watchSection"');
  expect(markup).toContain('data-i18n="watchDemo"');
  expect(markup).toContain('id="watchStatus" role="status" aria-live="polite"');
});
