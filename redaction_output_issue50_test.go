package main

import (
	"bytes"
	"encoding/base64"
	"errors"
	"image"
	"image/color"
	"image/png"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"golang.org/x/image/font"
	"golang.org/x/image/font/basicfont"
	"golang.org/x/image/math/fixed"
)

// No reporter image was available. Synthesize an on-device screenshot with
// API-key, phone and username text plus high-frequency detail in the selected
// region; all image/settings/output files stay in t.TempDir().
func issue50OutputFixture(t *testing.T) (*AnyPic, string, *image.NRGBA) {
	t.Helper()
	src := gradientImage(120, 96, false)
	for y := 24; y < 72; y++ {
		for x := 24; x < 108; x++ {
			shade := uint8(40)
			if (x+y)%2 == 0 {
				shade = 220
			}
			src.SetNRGBA(x, y, color.NRGBA{R: shade, G: shade, B: shade, A: 255})
		}
	}
	d := font.Drawer{Dst: src, Src: image.NewUniform(color.White), Face: basicfont.Face7x13}
	for i, text := range []string{"sk-TEST-123", "13800138000", "user: alice"} {
		d.Dot = fixed.P(25, 37+i*14)
		d.DrawString(text)
	}
	path := filepath.Join(t.TempDir(), "private-screenshot.png")
	writePNG(t, path, src)
	service := newTestService(t)
	added, err := service.AddPaths([]string{path})
	if err != nil || added.Added != 1 {
		t.Fatalf("add screenshot: %+v: %v", added, err)
	}
	return service, path, src
}

func issue50DecodePNG(t *testing.T, data []byte) image.Image {
	t.Helper()
	img, err := png.Decode(bytes.NewReader(data))
	if err != nil {
		t.Fatal(err)
	}
	return img
}

func issue50AssertOutputPixels(t *testing.T, label string, got, baseline image.Image, selected image.Rectangle) {
	t.Helper()
	if got.Bounds() != baseline.Bounds() {
		t.Fatalf("%s bounds = %v, want %v", label, got.Bounds(), baseline.Bounds())
	}
	changed := 0
	b := got.Bounds()
	for y := b.Min.Y; y < b.Max.Y; y++ {
		for x := b.Min.X; x < b.Max.X; x++ {
			gr, gg, gb, ga := got.At(x, y).RGBA()
			br, bg, bb, ba := baseline.At(x, y).RGBA()
			equal := gr == br && gg == bg && gb == bb && ga == ba
			if !image.Pt(x, y).In(selected) && !equal {
				t.Fatalf("%s changed an unselected pixel (%d,%d)", label, x, y)
			}
			if image.Pt(x, y).In(selected) {
				if ga != ba {
					t.Fatalf("%s changed source alpha (%d,%d)", label, x, y)
				}
				if !equal {
					changed++
				}
			}
		}
	}
	if changed < selected.Dx()*selected.Dy()/2 {
		t.Fatalf("%s changed only %d selected pixels; sensitive source detail survived", label, changed)
	}
}

func TestIssue50RedactedPixelsSurvivePreviewApplyExportAndBothClipboardModes(t *testing.T) {
	service, original, src := issue50OutputFixture(t)
	originalBytes, err := os.ReadFile(original)
	if err != nil {
		t.Fatal(err)
	}
	id := service.State().Items[0].ID
	baseStyle := FrameStyle{Background: "none", Radius: "none", Shadow: "off", Padding: "compact", Ratio: "1:1"}
	style := baseStyle
	style.Redactions = []RedactionRect{{X: .2, Y: .25, Width: .7, Height: .5}}
	baseline := decorateScreenshot(src, baseStyle)
	g := computeFrame(120, 96, baseStyle)
	ox, oy := g.contentOrigin()
	selected := image.Rect(24, 24, 108, 72).Add(image.Pt(ox, oy))

	preview, err := service.PreviewDecorated(id, style)
	if err != nil {
		t.Fatal(err)
	}
	const prefix = "data:image/png;base64,"
	if !strings.HasPrefix(preview.Image, prefix) {
		t.Fatal("transparent-margin preview did not preserve PNG pixels")
	}
	previewBytes, err := base64.StdEncoding.DecodeString(strings.TrimPrefix(preview.Image, prefix))
	if err != nil {
		t.Fatal(err)
	}
	issue50AssertOutputPixels(t, "preview", issue50DecodePNG(t, previewBytes), baseline, selected)

	snap, err := service.DecorateItem(id, style)
	if err != nil {
		t.Fatal(err)
	}
	decorated := snap.Items[0].Path
	if decorated == original || filepath.Dir(decorated) != filepath.Dir(original) {
		t.Fatalf("apply path = %q, must be a separate file beside the source", decorated)
	}
	data, err := os.ReadFile(decorated)
	if err != nil {
		t.Fatal(err)
	}
	issue50AssertOutputPixels(t, "applied PNG", issue50DecodePNG(t, data), baseline, selected)

	settings := service.State().Settings
	settings.Format = "png"
	settings.OutputMode = "folder"
	settings.OutputFolder = t.TempDir()
	if err := service.CompressIDs([]int64{id}, settings); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "redacted PNG compression", func() bool {
		s := service.State()
		return !s.Batch.Running && len(s.Items) == 1 && s.Items[0].Status == statusDone
	})
	result, err := service.ExportProcessed([]int64{id})
	if err != nil || len(result.Paths) != 1 {
		t.Fatalf("export = %+v: %v", result, err)
	}
	exported, err := os.ReadFile(result.Paths[0])
	if err != nil {
		t.Fatal(err)
	}
	issue50AssertOutputPixels(t, "exported PNG", issue50DecodePNG(t, exported), baseline, selected)

	stub := stubClipboard(t)
	stub.fileErr = nil
	fileCopy, err := service.CopyItemToClipboard(id)
	if err != nil || !fileCopy.File || len(stub.files) != 1 || len(stub.writes) != 0 {
		t.Fatalf("file copy = %+v: %v", fileCopy, err)
	}
	copied, err := os.ReadFile(stub.files[0])
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(copied, exported) {
		t.Fatal("clipboard file differs from the compressed, exported output")
	}
	issue50AssertOutputPixels(t, "clipboard file", issue50DecodePNG(t, copied), baseline, selected)

	stub.fileErr = errors.New("native file references unavailable")
	bitmapCopy, err := service.CopyItemToClipboard(id)
	if err != nil || bitmapCopy.File || bitmapCopy.Format != "PNG" || len(stub.writes) != 1 {
		t.Fatalf("bitmap copy = %+v: %v", bitmapCopy, err)
	}
	issue50AssertOutputPixels(t, "clipboard PNG fallback", issue50DecodePNG(t, stub.writes[0]), baseline, selected)
	untouched, err := os.ReadFile(original)
	if err != nil || !bytes.Equal(untouched, originalBytes) {
		t.Fatalf("original screenshot was changed: %v", err)
	}
	service.Cleanup()
}

func TestIssue50DragRoundoffKeepsIntegerPixelBoundaries(t *testing.T) {
	// Pointer -> normalized coordinates can land a few ulps below/above an
	// integer source pixel. CSS displays the same edge; do not redact a stray
	// row/column outside it because floor/ceil amplified floating-point noise.
	r := RedactionRect{X: .2 - 1e-15, Y: .25 - 1e-15, Width: .7 + 2e-15, Height: .5 + 2e-15}
	selected := image.Rect(24, 24, 108, 72)
	src := gradientImage(120, 96, false)
	if got := redactionPixels(r, src.Bounds()); got != selected {
		t.Fatalf("roundoff selection = %v, want exact pixel edges %v", got, selected)
	}
	issue50AssertOutputPixels(t, "roundoff mosaic", redactImage(src, []RedactionRect{r}), src, selected)
}
