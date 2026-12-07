import { describe, expect, test } from "bun:test";
import { clipboardCopyMessage, clipboardOutcomeMessage } from "../src/clipboard";
import { messagesIn } from "../src/locales";
import type { ClipboardCopy, CopyOutcome } from "../src/mygo";

const formatSize = (bytes: number) => `${bytes / 1024} KB`;

function payload(file: boolean, animated = false): ClipboardCopy {
  // The reporter supplied no image. Keep the reported formats and growth:
  // a 166 KB compressed WebP is a 945 KB PNG in the bitmap fallback.
  return {
    file, format: file ? "WEBP" : "PNG", bytes: (file ? 166 : 945) * 1024,
    sourceFormat: "WEBP", sourceBytes: 166 * 1024, animated,
  } as ClipboardCopy;
}

describe("issue49 clipboard copy presentation", () => {
  test.each([
    ["zh-Hans", "已复制文件 · WEBP · 166 KB"],
    ["en", "Copied file · WEBP · 166 KB"],
  ] as const)("a file copy names the exact file and size in %s", (locale, expected) => {
    expect(clipboardCopyMessage(payload(true), messagesIn(locale), formatSize)).toBe(expected);
    // A file reference preserves the complete animation, so it earns the
    // same message as a still file rather than a first-frame warning.
    expect(clipboardCopyMessage(payload(true, true), messagesIn(locale), formatSize)).toBe(expected);
  });

  test.each([
    ["zh-Hans", "已复制 PNG · 945 KB（原文件 166 KB）"],
    ["en", "Copied PNG · 945 KB (source file 166 KB)"],
  ] as const)("a bitmap fallback reports both sizes in %s", (locale, expected) => {
    expect(clipboardCopyMessage(payload(false), messagesIn(locale), formatSize)).toBe(expected);
  });

  test.each(["zh-Hans", "en"])("only a bitmap fallback warns about animation frames in %s", (locale) => {
    const messages = messagesIn(locale);
    expect(clipboardCopyMessage(payload(false, true), messages, formatSize))
      .toBe(messages.copiedImageAnimated("PNG", "945 KB", "166 KB"));
  });

  test.each(["zh-Hans", "en"])("automatic and tray copies use the same file and fallback descriptions in %s", (locale) => {
    const messages = messagesIn(locale);
    for (const file of [true, false]) {
      const copy = payload(file, true);
      const outcome = { copied: true, skipped: false, name: "capture.webp", clipboard: copy } as CopyOutcome;
      expect(clipboardOutcomeMessage(outcome, messages, formatSize))
        .toBe(clipboardCopyMessage(copy, messages, formatSize));
    }
  });

  test.each(["zh-Hans", "en"])("a skipped replacement never claims a file was copied in %s", (locale) => {
    const messages = messagesIn(locale);
    const outcome = { copied: false, skipped: true, name: "capture.webp" } as CopyOutcome;
    expect(clipboardOutcomeMessage(outcome, messages, formatSize)).toBe(messages.clipboardKept());
  });

  test.each(["zh-Hans", "en"])("dual representations disclose file and PNG sizes in %s", (locale) => {
    const messages = messagesIn(locale);
    for (const animated of [false, true]) {
      const copy = { ...payload(true, animated), bitmapBytes: 945 * 1024 };
      const expected = animated
        ? messages.copiedFileAndImageAnimated("WEBP", "166 KB", "945 KB")
        : messages.copiedFileAndImage("WEBP", "166 KB", "945 KB");
      expect(clipboardCopyMessage(copy, messages, formatSize)).toBe(expected);
      expect(clipboardOutcomeMessage({ copied: true, skipped: false, name: "capture.webp", clipboard: copy }, messages, formatSize)).toBe(expected);
    }
  });

  test.each([
    ["zh-Hans", "time", "已复制文件 · WEBP · 166 KB（PNG 准备超过 200ms，未附位图，部分应用可能无法粘贴图片）", "50MiB"],
    ["zh-Hans", "memory", "已复制文件 · WEBP · 166 KB（PNG 额外内存估算超出 50MiB，未附位图，部分应用可能无法粘贴图片）", "200ms"],
    ["en", "time", "Copied file · WEBP · 166 KB (PNG preparation exceeded 200ms; bitmap omitted, some apps may not paste an image)", "50MiB"],
    ["en", "memory", "Copied file · WEBP · 166 KB (estimated extra PNG memory exceeds 50MiB; bitmap omitted, some apps may not paste an image)", "200ms"],
  ] as const)("%s %s downgrade names its actual reason for direct, automatic and tray copies", (locale, bitmapOmitted, expected, otherLimit) => {
    const messages = messagesIn(locale);
    const copy = { ...payload(true), bitmapOmitted };
    const direct = clipboardCopyMessage(copy, messages, formatSize);
    expect(direct).toBe(expected);
    expect(direct).not.toContain(otherLimit);
    const outcome = { copied: true, skipped: false, name: "capture.webp", clipboard: copy } as CopyOutcome;
    expect(clipboardOutcomeMessage(outcome, messages, formatSize)).toBe(expected);
  });

  test.each(["zh-Hans", "en"])("an unavailable bitmap keeps the distinct error hint in %s", (locale) => {
    const messages = messagesIn(locale);
    expect(clipboardCopyMessage({ ...payload(true), bitmapOmitted: "unavailable" }, messages, formatSize))
      .toBe(messages.copiedFileBitmapUnavailable("WEBP", "166 KB"));
  });
});
