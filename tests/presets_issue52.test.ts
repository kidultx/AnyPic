import { describe, expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import type { Settings } from "../src/mygo";
import { messagesIn } from "../src/locales";
import { applyPreset, applyPresetParameters, changeManualSettings, defaultPresets, deletePresetInSettings, presetFromSettings, presetName, savePresetInSettings } from "../src/presets";

function settings(): Settings {
  return {
    format: "auto", quality: 82, maxDimension: 0, targetSize: 0, suffix: "-anypic",
    outputMode: "folder", outputFolder: "/chosen/folder", theme: "dark", language: "en", autoProcess: "off",
    screenshotShortcut: "Control+Alt+A", screenshotClipboard: "off", screenshotPipeline: "off",
    screenshotTool: "system", hideDockWhenTray: "off", openAtLogin: "off", presets: defaultPresets(), activePreset: "",
    watchFolder: "off", watchFolderPath: "", watchRecursive: "off", watchOutputFolder: "",
  };
}

test("issue 52: toolbar exposes preset selection and save as preset", () => {
  const markup = readFileSync(new URL("../index.html", import.meta.url), "utf8");
  expect(markup.includes('id="presetButton"')).toBe(true);
  expect(markup.includes('id="savePresetBtn"')).toBe(true);
  expect(markup.includes('data-i18n="presetSaveAs"')).toBe(true);
});

describe("issue 52 preset parameters", () => {
  test("built-ins have the requested values and target mode", () => {
    const source = settings();
    const document = applyPreset(source, "builtin-document");
    expect([document.format, document.quality, document.maxDimension, document.targetSize, document.suffix]).toEqual(["webp", 82, 1600, 512000, "-anypic"]);
    const social = applyPreset(document, "builtin-social");
    expect([social.format, social.quality, social.maxDimension, social.targetSize]).toEqual(["jpeg", 85, 1920, 0]);
    const lossless = applyPreset(social, "builtin-lossless");
    expect([lossless.format, lossless.maxDimension, lossless.targetSize]).toEqual(["png", 0, 0]);
    for (const key of ["outputMode", "outputFolder", "theme", "language", "autoProcess", "screenshotShortcut", "screenshotClipboard", "screenshotPipeline", "screenshotTool", "hideDockWhenTray", "openAtLogin"] as const) {
      expect(lossless[key]).toBe(source[key]);
    }
    expect(source.activePreset).toBe("");
    expect(source.format).toBe("auto");
    expect(() => applyPreset(source, "missing")).toThrow();
  });

  test.each(["format", "quality", "maxDimension", "targetSize", "suffix"] as const)("manual %s changes clear selection without editing the preset", (key) => {
    const source = applyPreset(settings(), "builtin-document");
    const value = { format: "jpeg", quality: 91, maxDimension: 2560, targetSize: 123456, suffix: "-manual" }[key];
    const next = changeManualSettings(source, { [key]: value });
    expect(next.activePreset).toBe("");
    expect(next[key]).toBe(value);
    expect(next.presets).toEqual(defaultPresets());
    expect(source.activePreset).toBe("builtin-document");
  });

  test("unrelated preferences and unchanged values keep the selected recipe", () => {
    const source = applyPreset(settings(), "builtin-social");
    expect(changeManualSettings(source, { theme: "light", language: "zh-Hans", outputFolder: "/other" }).activePreset).toBe("builtin-social");
    expect(changeManualSettings(source, { quality: 85 }).activePreset).toBe("builtin-social");
    expect(changeManualSettings(source, { activePreset: "" }).activePreset).toBe("");
  });

  test("save-as captures all five parameters, including exact custom target bytes", () => {
    const source = { ...settings(), format: "webp", quality: 73, maxDimension: 1600, targetSize: 123456, suffix: "-custom" };
    const captured = presetFromSettings(source);
    expect(captured).toEqual({ id: "", name: "", format: "webp", quality: 73, maxDimension: 1600, targetBytes: 123456, suffix: "-custom" });
    expect(Math.round((captured.targetBytes / 1024) * 1024)).toBe(123456);
    expect(Object.keys(captured).sort()).toEqual(["id", "name", "format", "quality", "maxDimension", "targetBytes", "suffix"].sort());
    const next = applyPresetParameters(settings(), captured);
    expect(next.targetSize).toBe(123456);
    source.targetSize = 654321;
    expect(captured.targetBytes).toBe(123456);
  });

  test("preset edits and deletion match desktop selection/restart semantics", () => {
    const original = settings();
    const created = savePresetInSettings(original, { ...presetFromSettings(original), name: "My recipe", targetBytes: 123456 }, () => "user-one");
    expect(created.presets.length).toBe(4);
    expect(created.activePreset).toBe("user-one");
    expect(created.targetSize).toBe(123456);
    const edited = savePresetInSettings(created, { ...created.presets[3]!, format: "jpeg", quality: 85, targetBytes: 987654 }, () => { throw new Error("must keep ID"); });
    expect(edited.presets.length).toBe(4);
    expect(edited.targetSize).toBe(987654);
    const stored = JSON.parse(JSON.stringify({ ...edited, targetSize: 1 })) as Settings;
    expect(applyPreset(stored, stored.activePreset).targetSize).toBe(987654);
    const other = applyPreset(edited, "builtin-social");
    const inactiveEdit = savePresetInSettings(other, { ...edited.presets[3]!, targetBytes: 432123 }, () => "unused");
    expect(inactiveEdit.activePreset).toBe("builtin-social");
    expect(inactiveEdit.targetSize).toBe(0);
    const deleted = deletePresetInSettings(edited, "user-one");
    expect(deleted.activePreset).toBe("");
    expect(deleted.targetSize).toBe(987654);
    expect(deleted.presets.length).toBe(3);
    expect(original.presets.length).toBe(3);
    let empty = deleted;
    for (const preset of empty.presets) empty = deletePresetInSettings(empty, preset.id);
    expect(JSON.stringify(empty.presets)).toBe("[]");
  });
});

describe("issue 52 preset names", () => {
  test.each(["en", "zh-Hans"] as const)("built-ins follow %s while literal names remain unchanged", (locale) => {
    const messages = messagesIn(locale);
    const presets = defaultPresets();
    expect(presets.map((preset) => presetName(preset, messages))).toEqual([messages.presetDocument(), messages.presetSocial(), messages.presetLossless()]);
    const literal = "自定义 <draft> & original";
    expect(presetName({ ...presets[0]!, name: literal }, messages)).toBe(literal);
    expect(presetName({ ...presets[0]!, id: "user-name", name: literal }, messages)).toBe(literal);
    expect(presets.every((preset) => preset.name === "")).toBe(true);
  });
});
