// Code generated from redaction.go by bun run generate. DO NOT EDIT.

export function redactionBlockSize(w: number, h: number): number {
  return Math.max(12, Math.round((Math.min(w, h) / 45)));
}
