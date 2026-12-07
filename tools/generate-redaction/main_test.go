package main

import (
	"bytes"
	"os"
	"testing"
)

func TestIssue50GeneratedPrivacyFormulaMatchesGoSource(t *testing.T) {
	source, err := os.ReadFile("../../redaction.go")
	if err != nil {
		t.Fatal(err)
	}
	first, err := generate(source)
	if err != nil {
		t.Fatal(err)
	}
	second, err := generate(source)
	if err != nil || !bytes.Equal(first, second) {
		t.Fatalf("formula generation is not byte-deterministic: %v", err)
	}
	committed, err := os.ReadFile("../../src/redaction-block-size.ts")
	if err != nil || !bytes.Equal(first, committed) {
		t.Fatalf("generated demo formula is stale; run bun run generate: %v", err)
	}
}

func TestIssue50FormulaGeneratorRejectsUnsupportedEdits(t *testing.T) {
	for _, body := range []string{
		"return max(12, int(math.Ceil(float64(min(w, h))/45)))",
		"return max(12, int(float64(min(w, h))/45))",
		"return max(12, int(math.Round(float64(min(w, h)/45))))",
		"return max(12, int(math.Round(float64(min(w, h))/45, 1)))",
		"return max(12, unknown(w))",
		"size := 12; return size",
		"return max(12, w+h)",
	} {
		_, err := generate([]byte("package main\nfunc redactionBlockSize(w, h int) int { " + body + " }"))
		if err == nil {
			t.Fatalf("unsupported formula silently generated: %s", body)
		}
	}
}
