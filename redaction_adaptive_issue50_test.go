package main

import (
	"bytes"
	"image"
	"image/color"
	"image/draw"
	"math"
	"os"
	"path/filepath"
	"testing"
)

// No reporter image was provided. Keep the reported 2400x1600 screenshot
// dimensions, real 36px outline-font text, and API-key/phone/user content.
// The committed, locally rendered fixture avoids runtime font dependencies.
func issue50RetinaText(t *testing.T) (*image.RGBA, image.Rectangle) {
	t.Helper()
	data, err := os.ReadFile("testdata/issue-50/retina-text-36px.png")
	if err != nil {
		t.Fatal(err)
	}
	decoded := issue50DecodePNG(t, data)
	if decoded.Bounds() != image.Rect(0, 0, 2400, 1600) {
		t.Fatalf("Retina fixture bounds = %v, want 2400x1600", decoded.Bounds())
	}
	src := image.NewRGBA(image.Rect(0, 0, 2400, 1600))
	draw.Draw(src, src.Bounds(), decoded, image.Point{}, draw.Src)
	return src, image.Rect(108, 180, 864, 396)
}

func issue50LuminanceStats(img image.Image, area image.Rectangle) (variance, entropy float64) {
	var histogram [256]int
	var sum, squared float64
	count := float64(area.Dx() * area.Dy())
	for y := area.Min.Y; y < area.Max.Y; y++ {
		for x := area.Min.X; x < area.Max.X; x++ {
			shade := color.GrayModel.Convert(img.At(x, y)).(color.Gray).Y
			histogram[shade]++
			value := float64(shade)
			sum += value
			squared += value * value
		}
	}
	variance = squared/count - (sum/count)*(sum/count)
	for _, n := range histogram {
		if n != 0 {
			p := float64(n) / count
			entropy -= p * math.Log2(p)
		}
	}
	return variance, entropy
}

// A 36px glyph must lose all within-cell structure at this image size. The
// old 12px grid leaves several distinct shades inside these glyph-size cells;
// counting changed pixels alone would have accepted that leaking result.
func issue50AssertRetinaTextFlattened(t *testing.T, label string, got, source image.Image, selected image.Rectangle) {
	t.Helper()
	const glyphCell = 36 // expected security scale for a 1600px short side
	textCells := 0
	for by := selected.Min.Y; by < selected.Max.Y; by += glyphCell {
		for bx := selected.Min.X; bx < selected.Max.X; bx += glyphCell {
			cell := image.Rect(bx, by, min(bx+glyphCell, selected.Max.X), min(by+glyphCell, selected.Max.Y))
			originalVariance, _ := issue50LuminanceStats(source, cell)
			if originalVariance > 1000 {
				textCells++
			}
			variance, entropy := issue50LuminanceStats(got, cell)
			if variance > 0.01 || entropy > 0.01 {
				t.Fatalf("%s retains within-glyph structure at %v: luminance variance %.2f, entropy %.3f bits; want both <= 0.01", label, cell, variance, entropy)
			}
		}
	}
	if textCells < 10 {
		t.Fatalf("fixture has only %d high-contrast text cells; need real visible 36px glyphs", textCells)
	}
	t.Logf("%s: %d high-contrast 36px text cells flattened; every cell variance/entropy <= 0.01", label, textCells)
}

func TestIssue50Retina36pxTextLosesWithinGlyphStructure(t *testing.T) {
	src, selected := issue50RetinaText(t)
	before := append([]byte(nil), src.Pix...)
	got := redactImage(src, []RedactionRect{{
		X: float64(selected.Min.X) / 2400, Y: float64(selected.Min.Y) / 1600,
		Width: float64(selected.Dx()) / 2400, Height: float64(selected.Dy()) / 1600,
	}})
	issue50AssertRetinaTextFlattened(t, "2400x1600 mosaic", got, src, selected)
	if !bytes.Equal(src.Pix, before) {
		t.Fatal("redaction mutated the high-resolution original")
	}
}

func TestIssue50RetinaTextStaysFlattenedInAppliedPNG(t *testing.T) {
	src, selected := issue50RetinaText(t)
	path := filepath.Join(t.TempDir(), "retina-private.png")
	writePNG(t, path, src)
	service := issue50PreviewService(t, path, 2400, 1600)
	style := FrameStyle{
		Background: "none", Radius: "none", Shadow: "off", Padding: "compact",
		Redactions: []RedactionRect{{
			X: float64(selected.Min.X) / 2400, Y: float64(selected.Min.Y) / 1600,
			Width: float64(selected.Dx()) / 2400, Height: float64(selected.Dy()) / 1600,
		}},
	}
	result, err := service.DecorateItem(1, style)
	if err != nil {
		t.Fatal(err)
	}
	data, err := os.ReadFile(result.Items[0].Path)
	if err != nil {
		t.Fatal(err)
	}
	applied := issue50DecodePNG(t, data)
	ox, oy := computeFrame(2400, 1600, style).contentOrigin()
	// Move the source view by the same canvas padding, so cell statistics use
	// identical locations without treating transparent margins as source text.
	shifted := &issue50ShiftedImage{Image: src, offset: image.Pt(ox, oy)}
	issue50AssertRetinaTextFlattened(t, "applied high-resolution PNG", applied, shifted, selected.Add(shifted.offset))
	service.Cleanup()
}

type issue50ShiftedImage struct {
	image.Image
	offset image.Point
}

func (img *issue50ShiftedImage) At(x, y int) color.Color {
	return img.Image.At(x-img.offset.X, y-img.offset.Y)
}

func (img *issue50ShiftedImage) Bounds() image.Rectangle {
	return img.Image.Bounds().Add(img.offset)
}

func TestIssue50BlockSizeUsesTheOrientedImageShortSide(t *testing.T) {
	for _, size := range []struct{ w, h, want int }{
		{120, 96, 12}, {940, 640, 14}, {562, 2000, 12}, {563, 2000, 13},
		{1920, 1080, 24}, {2400, 1600, 36}, {1600, 2400, 36},
		{3840, 2160, 48}, {4000, 3000, 67}, {1, 4000, 12},
	} {
		if got := redactionBlockSize(size.w, size.h); got != size.want {
			t.Errorf("%dx%d block = %d, want %d", size.w, size.h, got, size.want)
		}
	}
}
