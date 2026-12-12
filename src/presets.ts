import type { Preset, Settings } from "./mygo";

// Browser demo defaults mirror the Go service; persisted desktop values always
// come from settings.json through the typed bridge.
export function defaultPresets(): Preset[] {
  return [
    { id: "builtin-document", name: "", format: "webp", quality: 82, maxDimension: 1600, targetBytes: 500 * 1024, suffix: "-anypic" },
    { id: "builtin-social", name: "", format: "jpeg", quality: 85, maxDimension: 1920, targetBytes: 0, suffix: "-anypic" },
    { id: "builtin-lossless", name: "", format: "png", quality: 82, maxDimension: 0, targetBytes: 0, suffix: "-anypic" },
  ];
}

export function presetFromSettings(settings: Settings): Preset {
  return {
    id: "", name: "", format: settings.format, quality: settings.quality,
    maxDimension: settings.maxDimension, targetBytes: settings.targetSize, suffix: settings.suffix,
  };
}

export function applyPreset(settings: Settings, id: string): Settings {
  if (!id) return { ...settings, activePreset: "" };
  const preset = settings.presets.find((entry) => entry.id === id);
  if (!preset) throw new Error("unknown preset");
  return {
    ...settings, activePreset: id, format: preset.format, quality: preset.quality,
    maxDimension: preset.maxDimension, targetSize: preset.targetBytes, suffix: preset.suffix,
  };
}

export function changesCompression(settings: Settings, patch: Partial<Settings>): boolean {
  return (["format", "quality", "maxDimension", "targetSize", "suffix"] as const)
    .some((key) => key in patch && patch[key] !== settings[key]);
}

export function changeManualSettings(settings: Settings, patch: Partial<Settings>): Settings {
  return { ...settings, ...patch, activePreset: changesCompression(settings, patch) ? "" : settings.activePreset };
}
