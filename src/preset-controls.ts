import { AnyPic, type Preset, type Settings } from "./mygo";
import { language, t } from "./i18n";
import { $, $$, closeModal, formatBytes, icon, openModal, showError } from "./ui";
import { applyPreset, deletePresetInSettings, presetFromSettings, presetName, savePresetInSettings } from "./presets";

interface Context {
  settings(): Settings;
  demo(): boolean;
  mutate(action: () => Promise<Settings>): Promise<Settings>;
  applyDemo(settings: Settings): void;
  confirmDelete(name: string): Promise<boolean>;
  refresh(): void;
}

let context: Context;
let busy = false;
let draft: Preset | null = null;
let originalName = "";
let returnFocus: HTMLElement | null = null;
let menuSignature = "";
let managerSignature = "";
let typed = "";
let typedAt = 0;

export const presetsBusy = () => busy;

function summary(preset: Preset): string {
  const format = preset.format === "auto" ? t.autoFormat() : preset.format === "jpeg" ? "JPG" : preset.format === "webp" ? "WebP" : "PNG";
  const quality = preset.format === "png" ? [t.formatLossless()] : preset.targetBytes ? [] : [`${preset.quality}%`];
  return [format, ...quality,
    preset.maxDimension ? `${preset.maxDimension} px` : t.keepOriginalSize(),
    preset.targetBytes ? formatBytes(preset.targetBytes) : t.noSizeLimit(), preset.suffix].join(" · ");
}

function closeMenu(restoreFocus = false) {
  $("#presetMenu").hidden = true;
  $("#presetButton").setAttribute("aria-expanded", "false");
  if (restoreFocus) $("#presetButton").focus({ preventScroll: true });
}

function optionButtons() {
  return $$<HTMLButtonElement>("#presetOptions button");
}

function focusOption(index: number) {
  const buttons = optionButtons();
  const button = buttons[(index + buttons.length) % buttons.length];
  for (const entry of buttons) entry.tabIndex = entry === button ? 0 : -1;
  button?.focus({ preventScroll: true });
  // Only explicit keyboard navigation may scroll a long popup list.
  if (button) {
    const list = $("#presetOptions");
    if (button.offsetTop < list.scrollTop) list.scrollTop = button.offsetTop;
    else if (button.offsetTop + button.offsetHeight > list.scrollTop + list.clientHeight) list.scrollTop = button.offsetTop + button.offsetHeight - list.clientHeight;
  }
}

function renderOptions() {
  const settings = context.settings();
  const focusedID = (document.activeElement as HTMLElement | null)?.dataset.presetId;
  const options = [{ id: "", label: t.presetCustom(), detail: "" }, ...settings.presets.map((preset) => ({
    id: preset.id, label: presetName(preset, t), detail: summary(preset),
  }))];
  const nodes = options.map((option) => {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "preset-option";
    button.dataset.presetId = option.id;
    button.setAttribute("role", "option");
    button.setAttribute("aria-selected", String(option.id === settings.activePreset));
    button.tabIndex = option.id === settings.activePreset ? 0 : -1;
    const copy = document.createElement("span");
    const label = document.createElement("span");
    label.className = "preset-option-name";
    label.textContent = option.label;
    copy.append(label);
    if (option.detail) {
      const detail = document.createElement("small");
      detail.textContent = option.detail;
      copy.append(detail);
    }
    button.append(copy);
    if (option.id === settings.activePreset) button.insertAdjacentHTML("beforeend", icon("check"));
    button.addEventListener("click", () => void selectPreset(option.id));
    return button;
  });
  $("#presetOptions").replaceChildren(...nodes);
  if (focusedID !== undefined) focusOption(Math.max(0, options.findIndex((option) => option.id === focusedID)));
}

function openMenu() {
  if (busy) return;
  renderOptions();
  $("#presetMenu").hidden = false;
  $("#presetButton").setAttribute("aria-expanded", "true");
  focusOption(Math.max(0, optionButtons().findIndex((button) => button.getAttribute("aria-selected") === "true")));
}

async function perform(action: () => Promise<Settings>, demo: (settings: Settings) => Settings): Promise<boolean> {
  if (busy) return false;
  busy = true;
  context.refresh();
  try {
    if (context.demo()) context.applyDemo(demo(context.settings()));
    else await context.mutate(action);
    return true;
  } catch (error) {
    showError(error, t.presetOperationFailed());
    return false;
  } finally {
    busy = false;
    context.refresh();
  }
}

async function selectPreset(id: string) {
  closeMenu(true);
  await perform(() => AnyPic.selectPreset(id), (settings) => applyPreset(settings, id));
}

function rememberFocus() {
  if (!$("#presetModal").classList.contains("open")) {
    const current = document.activeElement as HTMLElement | null;
    returnFocus = current?.closest("#presetMenu") ? $("#presetButton") : current;
  }
}

function closePresets() {
  if (busy) return;
  closeModal($("#presetModal"));
  draft = null;
  (returnFocus ?? $("#presetButton")).focus({ preventScroll: true });
}

function renderManager() {
  const settings = context.settings();
  const signature = JSON.stringify([language, settings.presets]);
  if (signature === managerSignature) return;
  managerSignature = signature;
  const nodes: HTMLElement[] = settings.presets.map((preset) => {
    const row = document.createElement("div");
    row.className = "preset-manager-row";
    const copy = document.createElement("div");
    copy.className = "preset-manager-copy";
    const name = document.createElement("strong");
    name.textContent = presetName(preset, t);
    const detail = document.createElement("p");
    detail.className = "field-note";
    detail.textContent = summary(preset);
    copy.append(name, detail);
    row.append(copy);
    for (const [label, action] of [[t.presetEdit(), () => openEditor(preset)], [t.presetDelete(), () => void deletePreset(preset)]] as const) {
      const button = document.createElement("button");
      button.type = "button";
      button.className = "secondary-btn small";
      button.textContent = label;
      button.setAttribute("aria-label", `${label}: ${presetName(preset, t)}`);
      button.addEventListener("click", action);
      row.append(button);
    }
    return row;
  });
  if (!nodes.length) {
    const empty = document.createElement("p");
    empty.className = "field-note";
    empty.textContent = t.presetEmpty();
    nodes.push(empty);
  }
  $("#presetManager").replaceChildren(...nodes);
}

function openManager() {
  rememberFocus();
  closeMenu();
  draft = null;
  $("#presetForm").hidden = true;
  $("#presetManager").hidden = false;
  $("#presetSubmit").hidden = true;
  $("#presetTitle").textContent = t.presetManage();
  renderManager();
  openModal($("#presetModal"));
  ($<HTMLButtonElement>("#presetManager button, #presetClose")).focus({ preventScroll: true });
}

function updateEditorMode() {
  if (!draft) return;
  $$<HTMLButtonElement>("#presetFormat button").forEach((button) => {
    const active = button.dataset.format === draft?.format;
    button.classList.toggle("active", active);
    button.setAttribute("aria-pressed", String(active));
    button.disabled = busy;
  });
  const target = Number($<HTMLInputElement>("#presetTarget").value) > 0;
  $<HTMLInputElement>("#presetQuality").disabled = busy || draft.format === "png" || target;
  $("#presetQualityNote").hidden = draft.format !== "png" && !target;
  $("#presetQualityNote").textContent = draft.format === "png" ? t.pngTipText() : draft.format === "auto" ? t.targetAutoQuality() : t.targetLossyNote();
}

function openEditor(preset?: Preset) {
  rememberFocus();
  closeMenu();
  draft = preset ? { ...preset } : presetFromSettings(context.settings());
  originalName = preset ? presetName(preset, t) : "";
  $("#presetTitle").textContent = preset ? t.presetEditTitle() : t.presetSaveTitle();
  $("#presetManager").hidden = true;
  $("#presetForm").hidden = false;
  $("#presetSubmit").hidden = false;
  $<HTMLInputElement>("#presetName").value = originalName;
  $<HTMLInputElement>("#presetQuality").value = String(draft.quality);
  $<HTMLInputElement>("#presetDimension").value = String(draft.maxDimension);
  // Division by 1024 is exact, including custom caps not divisible by 1 KB.
  $<HTMLInputElement>("#presetTarget").value = String(draft.targetBytes / 1024);
  $<HTMLInputElement>("#presetSuffix").value = draft.suffix;
  $("#presetError").hidden = true;
  $("#presetName").removeAttribute("aria-invalid");
  updateEditorMode();
  openModal($("#presetModal"));
  $("#presetName").focus({ preventScroll: true });
}

async function saveDraft(event: Event) {
  event.preventDefault();
  if (!draft || busy) return;
  const name = $<HTMLInputElement>("#presetName").value.trim();
  const quality = Number($<HTMLInputElement>("#presetQuality").value);
  const maxDimension = Number($<HTMLInputElement>("#presetDimension").value);
  const targetKB = Number($<HTMLInputElement>("#presetTarget").value);
  const error = !name ? t.goErrPresetNameRequired() :
    !Number.isInteger(quality) || quality < 1 || quality > 100 || !Number.isInteger(maxDimension) || maxDimension < 0 || (maxDimension > 0 && maxDimension < 320) || !Number.isFinite(targetKB) || targetKB < 0 || targetKB > 256000 ? t.presetInvalidParameters() : "";
  if (error) {
    $("#presetError").textContent = error;
    $("#presetError").hidden = false;
    $("#presetName").setAttribute("aria-invalid", String(!name));
    return;
  }
  const preset: Preset = {
    ...draft, name: !draft.name && name === originalName ? "" : name, quality, maxDimension,
    targetBytes: Math.round(targetKB * 1024), suffix: $<HTMLInputElement>("#presetSuffix").value,
  };
  const saved = await perform(() => AnyPic.savePreset(preset), (settings) => savePresetInSettings(settings, preset, () => `user-${crypto.randomUUID()}`));
  if (saved) {
    closePresets();
    announce(t.presetSaved());
  }
}

async function deletePreset(preset: Preset) {
  closePresets();
  if (!await context.confirmDelete(presetName(preset, t))) {
    openManager();
    return;
  }
  const deleted = await perform(() => AnyPic.deletePreset(preset.id), (settings) => deletePresetInSettings(settings, preset.id));
  openManager();
  if (deleted) announce(t.presetDeleted());
}

function announce(message: string) {
  // The selected value/list already shows the change. A visual success toast
  // would cover Save as preset or the next editor at the minimum window size.
  $("#presetStatus").replaceChildren(document.createTextNode(message));
}

export function renderPresets() {
  if (!context) return;
  const settings = context.settings();
  const preset = settings.presets.find((entry) => entry.id === settings.activePreset);
  const label = preset ? presetName(preset, t) : t.presetCustom();
  $("#presetValue").textContent = label;
  $("#presetButton").setAttribute("aria-label", `${t.presetLabel()}: ${label}`);
  $<HTMLButtonElement>("#presetButton").disabled = busy;
  $<HTMLButtonElement>("#savePresetBtn").disabled = busy;
  $$<HTMLButtonElement>("#presetModal button").forEach((button) => { button.disabled = busy; });
  $$<HTMLInputElement>("#presetForm input").forEach((input) => { input.disabled = busy; });
  updateEditorMode();
  const signature = JSON.stringify([language, settings.presets, settings.activePreset]);
  if (!$("#presetMenu").hidden && signature !== menuSignature) renderOptions();
  menuSignature = signature;
  if (!$("#presetManager").hidden) renderManager();
}

export function initPresets(next: Context) {
  context = next;
  $("#presetButton").addEventListener("click", () => $("#presetMenu").hidden ? openMenu() : closeMenu(true));
  $("#presetButton").addEventListener("keydown", (event) => {
    if (!["ArrowDown", "ArrowUp"].includes(event.key)) return;
    event.preventDefault();
    openMenu();
  });
  $("#presetOptions").addEventListener("keydown", (event) => {
    const buttons = optionButtons();
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
    if (["ArrowDown", "ArrowUp", "Home", "End", "Escape"].includes(event.key)) {
      event.preventDefault();
      event.stopPropagation();
      if (event.key === "Escape") closeMenu(true);
      else focusOption(event.key === "Home" ? 0 : event.key === "End" ? buttons.length - 1 : index + (event.key === "ArrowDown" ? 1 : -1));
    } else if (event.key.length === 1 && event.key !== " " && !event.metaKey && !event.ctrlKey) {
      typed = Date.now() - typedAt > 700 ? event.key : typed + event.key;
      typedAt = Date.now();
      const nextIndex = buttons.findIndex((button) => button.querySelector(".preset-option-name")?.textContent?.toLocaleLowerCase().startsWith(typed.toLocaleLowerCase()));
      if (nextIndex >= 0) focusOption(nextIndex);
    }
  });
  document.addEventListener("pointerdown", (event) => { if (!$("#presetToolbar").contains(event.target as Node)) closeMenu(); });
  document.addEventListener("focusin", (event) => { if (!$("#presetToolbar").contains(event.target as Node)) closeMenu(); });
  $("#savePresetBtn").addEventListener("click", () => openEditor());
  $("#managePresetsBtn").addEventListener("click", openManager);
  $$("#presetClose, #presetCancel, [data-close-presets]").forEach((button) => button.addEventListener("click", closePresets));
  $("#presetForm").addEventListener("submit", (event) => void saveDraft(event));
  $("#presetForm").addEventListener("input", () => {
    $("#presetError").hidden = true;
    $("#presetName").removeAttribute("aria-invalid");
  });
  $("#presetFormat").addEventListener("click", (event) => {
    const button = (event.target as HTMLElement).closest<HTMLButtonElement>("button[data-format]");
    if (!draft || !button || button.disabled) return;
    draft.format = button.dataset.format ?? "auto";
    updateEditorMode();
  });
  $("#presetTarget").addEventListener("input", updateEditorMode);
  $("#presetModal").addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      closePresets();
    } else if (event.key === "Tab") {
      const controls = $$<HTMLElement>("#presetModal button, #presetModal input").filter((element) => element.offsetParent !== null && !(element as HTMLButtonElement).disabled);
      const target = event.shiftKey ? controls.at(-1) : controls[0];
      if (document.activeElement === (event.shiftKey ? controls[0] : controls.at(-1))) {
        event.preventDefault();
        target?.focus({ preventScroll: true });
      }
    }
  });
}
