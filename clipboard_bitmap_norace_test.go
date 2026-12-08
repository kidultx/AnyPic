//go:build !race

package main

// clipboardBitmapTestRace reports whether this test binary is race-
// instrumented. Without it, tests assert the production 200ms deadline.
const clipboardBitmapTestRace = false
