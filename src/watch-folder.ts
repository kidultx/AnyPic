import { AnyPic, type Settings, type WatchStatus } from "./mygo";
import type { Messages } from "./locales";
import { t } from "./i18n";
import { $, showError, showToast } from "./ui";

interface Context {
  settings(): Settings;
  demo(): boolean;
  save(patch: Partial<Settings>): Promise<Settings>;
  stopped(): void;
}

let context: Context;
let status: WatchStatus = emptyWatchStatus();

export function emptyWatchStatus(): WatchStatus {
  return { state: "off", folder: "", processed: 0, pending: 0, overflow: 0, skipped: 0, failed: 0, errorKind: "", error: "" };
}

export function watchStatusText(current: WatchStatus, messages: Messages): string {
  const parts = [current.state === "error"
    ? current.errorKind === "output" ? messages.watchOutputUnavailable(current.error) : messages.watchInputUnavailable(current.error)
    : current.state === "starting" ? messages.watchPreparing()
    : current.state === "watching" ? messages.watchListening(current.folder) : messages.watchOff()];
  if (current.state !== "off" || current.processed > 0) parts.push(messages.watchProcessed(current.processed));
  if (current.pending > 0) parts.push(messages.watchPending(current.pending));
  if (current.overflow > 0) parts.push(messages.watchOverflow(current.overflow));
  if (current.skipped > 0) parts.push(messages.watchSkipped(current.skipped));
  if (current.failed > 0) parts.push(messages.watchFailed(current.failed));
  return parts.join(" · ");
}

export function updateWatchStatus(next: WatchStatus, notify = true) {
  const previous = status;
  status = next;
  if (next.state === "error" && context && next.folder === context.settings().watchFolderPath) context.stopped();
  if (notify) {
    if (next.overflow > 0 && next.overflow !== previous.overflow) showToast(t.watchOverflow(next.overflow), "info");
    if (next.skipped > previous.skipped) showToast(t.watchSkipped(next.skipped), "info");
    if (next.failed > previous.failed) showToast(t.watchFailed(next.failed), "error");
    if (next.state === "error" && (previous.state !== "error" || next.error !== previous.error)) {
      showToast(watchStatusText(next, t), "error");
    }
  }
  if (context) renderWatchFolder();
}

async function save(patch: Partial<Settings>) {
  try {
    await context.save(patch);
  } catch (error) {
    // A rejected path is persisted as off by Go. Refresh the runtime state
    // so the optimistic switch cannot stay on after that response failed.
    await AnyPic.state().then((snapshot) => updateWatchStatus(snapshot.watch, false)).catch(() => {});
    showError(error, t.watchSettingsFailed());
  }
  renderWatchFolder();
}

async function choose(output: boolean) {
  try {
    const path = await (output ? AnyPic.chooseWatchOutputFolder() : AnyPic.chooseWatchFolder());
    if (path) await save(output ? { watchOutputFolder: path } : { watchFolderPath: path });
  } catch (error) {
    showError(error, t.watchSettingsFailed());
  }
}

export function renderWatchFolder() {
  if (!context) return;
  const s = context.settings();
  const demo = context.demo();
  const toggle = $<HTMLInputElement>("#watchToggle");
  toggle.checked = s.watchFolder === "on";
  toggle.disabled = demo || !s.watchFolderPath;
  const recursive = $<HTMLInputElement>("#watchRecursiveToggle");
  recursive.checked = s.watchRecursive === "on";
  recursive.disabled = demo;
  const folder = $("#watchFolderPath");
  folder.textContent = s.watchFolderPath || t.watchChooseFirst();
  folder.title = s.watchFolderPath;
  const output = $("#watchOutputPath");
  output.textContent = s.watchOutputFolder || t.watchOutputDefault();
  output.title = s.watchOutputFolder;
  $<HTMLButtonElement>("#watchChooseFolder").disabled = demo;
  $<HTMLButtonElement>("#watchChooseOutput").disabled = demo;
  $("#watchResetOutput").hidden = !s.watchOutputFolder;
  $<HTMLButtonElement>("#watchResetOutput").disabled = demo;
  $("#watchDemoNote").hidden = !demo;
  const state = $("#watchStatus");
  state.hidden = demo;
  state.textContent = demo ? "" : watchStatusText(status, t);
  state.classList.toggle("watch-error", !demo && status.state === "error");
  const indicator = $("#watchIndicator");
  indicator.hidden = demo || status.state === "off";
  indicator.textContent = status.state === "error" ? t.watchUnavailable()
    : status.state === "starting" ? t.watchPreparing() : t.watchSummary(status.processed);
  indicator.title = watchStatusText(status, t);
  indicator.classList.toggle("watch-error", status.state === "error");
}

export function initWatchFolder(next: Context) {
  context = next;
  $("#watchToggle").addEventListener("change", (event) => {
    void save({ watchFolder: (event.target as HTMLInputElement).checked ? "on" : "off" });
  });
  $("#watchRecursiveToggle").addEventListener("change", (event) => {
    void save({ watchRecursive: (event.target as HTMLInputElement).checked ? "on" : "off" });
  });
  $("#watchChooseFolder").addEventListener("click", () => void choose(false));
  $("#watchChooseOutput").addEventListener("click", () => void choose(true));
  $("#watchResetOutput").addEventListener("click", () => void save({ watchOutputFolder: "" }));
}
