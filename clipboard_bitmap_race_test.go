//go:build race

package main

// clipboardBitmapTestRace reports whether this test binary is race-
// instrumented. -race slows the pure-Go filter/deflate loops by roughly an
// order of magnitude, so wall-clock budgets are not comparable. Tests scale
// only the cap; the measured work and the relative 16-bit comparison stay the
// same.
const clipboardBitmapTestRace = true
