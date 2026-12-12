import type { Preset, Settings } from "./mygo";
import type { Messages } from "./locales";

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
  return { ...applyPresetParameters(settings, preset), activePreset: id };
}

export function applyPresetParameters(settings: Settings, preset: Preset): Settings {
  return {
    ...settings, format: preset.format, quality: preset.quality,
    maxDimension: preset.maxDimension, targetSize: preset.targetBytes, suffix: preset.suffix,
  };
}

export function changesCompression(settings: Settings, patch: Partial<Settings>): boolean {
  return (["format", "quality", "maxDimension", "targetSize", "suffix"] as const)
    .some((key) => key in patch && patch[key] !== settings[key]);
}

export function changeManualSettings(settings: Settings, patch: Partial<Settings>): Settings {
  return { ...settings, ...patch, activePreset: changesCompression(settings, patch) ? "" : patch.activePreset ?? settings.activePreset };
}

export function presetName(preset: Preset, messages: Messages): string {
  if (preset.name) return preset.name;
  switch (preset.id) {
    case "builtin-document": return messages.presetDocument();
    case "builtin-social": return messages.presetSocial();
    case "builtin-lossless": return messages.presetLossless();
    default: return preset.id;
  }
}

// The browser demo follows the same create/edit/delete state transitions as
// the service. Neither these helpers nor preset selection accepts a queue.
export function savePresetInSettings(settings: Settings, preset: Preset, newID: () => string): Settings {
  const creating = !preset.id;
  const nextPreset = { ...preset, id: preset.id || newID() };
  if (!creating && !settings.presets.some((entry) => entry.id === preset.id)) throw new Error("unknown preset");
  const next = {
    ...settings,
    presets: creating ? [...settings.presets, nextPreset] : settings.presets.map((entry) => entry.id === preset.id ? nextPreset : entry),
    activePreset: creating ? nextPreset.id : settings.activePreset,
  };
  return applyPreset(next, next.activePreset);
}

export function deletePresetInSettings(settings: Settings, id: string): Settings {
  if (!settings.presets.some((entry) => entry.id === id)) throw new Error("unknown preset");
  return {
    ...settings, presets: settings.presets.filter((entry) => entry.id !== id),
    activePreset: settings.activePreset === id ? "" : settings.activePreset,
  };
}
