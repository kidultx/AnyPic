import type { Messages } from "./locales";
import type { ClipboardCopy, CopyOutcome } from "./mygo";

/* One description for every copy entry point: the payload, its actual size,
   and whether a bitmap fallback left the other animation frames behind. */
export function clipboardCopyMessage(
  copy: Readonly<ClipboardCopy>,
  messages: Messages,
  formatSize: (bytes: number) => string,
): string {
  const size = formatSize(copy.bytes);
  if (copy.file) return messages.copiedFile(copy.format, size);
  const source = formatSize(copy.sourceBytes);
  return copy.animated
    ? messages.copiedImageAnimated(copy.format, size, source)
    : messages.copiedImage(copy.format, size, source);
}

/* Automatic capture replacement and the tray return the same payload facts
   as explicit copies. Keep their notifications equally specific. */
export function clipboardOutcomeMessage(
  outcome: Readonly<CopyOutcome>,
  messages: Messages,
  formatSize: (bytes: number) => string,
): string {
  if (!outcome.copied) return messages.clipboardKept();
  return outcome.clipboard
    ? clipboardCopyMessage(outcome.clipboard, messages, formatSize)
    : messages.copiedCompressed();
}
