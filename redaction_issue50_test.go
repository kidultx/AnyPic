package main

import (
	"bytes"
	"encoding/base64"
	"encoding/json"
	"image"
	"image/color"
	"image/png"
	"math"
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"
)

// No original private screenshot was provided. This synthetic fixture keeps
// screenshot-like high-contrast fine detail that would reveal text before
// redaction, and an opaque PNG-compatible pixel layout.
func issue50SensitiveImage(w, h int) *image.RGBA {
	img := image.NewRGBA(image.Rect(0, 0, w, h))
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			v := uint8(0)
			if (x+y)%2 == 0 {
				v = 255
			}
			img.SetRGBA(x, y, color.RGBA{R: v, G: v, B: v, A: 255})
		}
	}
	return img
}

// JSON lets this regression compile on the old FrameStyle: the old DTO ignores
// redactions, so the test fails because the selected content stays sharp.
func TestIssue50RedactionChangesOnlySelectedPixels(t *testing.T) {
	src := issue50SensitiveImage(96, 72)
	before := append([]byte(nil), src.Pix...)
	var style FrameStyle
	if err := json.Unmarshal([]byte(`{"background":"none","radius":"none","shadow":"off","redactions":[{"x":0.25,"y":0.25,"width":0.5,"height":0.5}]}`), &style); err != nil {
		t.Fatal(err)
	}
	baselineStyle := style
	if err := json.Unmarshal([]byte(`{"redactions":[]}`), &baselineStyle); err != nil {
		t.Fatal(err)
	}
	baseline := decorateScreenshot(src, baselineStyle)
	got := decorateScreenshot(src, style)
	g := computeFrame(96, 72, style)
	ox, oy := g.contentOrigin()
	selected := image.Rect(ox+24, oy+18, ox+72, oy+54)
	changed := 0
	for y := 0; y < got.Bounds().Dy(); y++ {
		for x := 0; x < got.Bounds().Dx(); x++ {
			pixel := got.RGBAAt(x, y)
			if image.Pt(x, y).In(selected) {
				if pixel == baseline.RGBAAt(x, y) {
					t.Errorf("selected pixel (%d,%d) still has the source's fine detail", x, y)
					return
				}
				if pixel.R < 120 || pixel.R > 135 || pixel.G != pixel.R || pixel.B != pixel.R || pixel.A != 255 {
					t.Fatalf("selected pixel (%d,%d) = %v, want an averaged opaque gray", x, y, pixel)
				}
				changed++
			} else if pixel != baseline.RGBAAt(x, y) {
				t.Fatalf("pixel outside redaction (%d,%d) changed", x, y)
			}
		}
	}
	if changed != selected.Dx()*selected.Dy() {
		t.Fatalf("changed %d selected pixels, want %d", changed, selected.Dx()*selected.Dy())
	}
	if !bytes.Equal(before, src.Pix) {
		t.Fatal("redaction mutated the original source pixels")
	}
}

func TestIssue50MultipleRedactionsAndOverlaps(t *testing.T) {
	src := issue50SensitiveImage(96, 72)
	before := append([]byte(nil), src.Pix...)
	first := image.Rect(12, 12, 60, 36)
	second := image.Rect(36, 24, 84, 48)
	got := redactImage(src, []RedactionRect{
		{X: 12.0 / 96, Y: 12.0 / 72, Width: 48.0 / 96, Height: 24.0 / 72},
		{X: 36.0 / 96, Y: 24.0 / 72, Width: 48.0 / 96, Height: 24.0 / 72},
	})
	for y := 0; y < 72; y++ {
		for x := 0; x < 96; x++ {
			pixel := color.RGBAModel.Convert(got.At(x, y)).(color.RGBA)
			if point := image.Pt(x, y); point.In(first) || point.In(second) {
				if pixel != (color.RGBA{R: 128, G: 128, B: 128, A: 255}) {
					t.Fatalf("selected/overlap pixel (%d,%d) = %v, want the source block average", x, y, pixel)
				}
			} else if pixel != src.RGBAAt(x, y) {
				t.Fatalf("unselected pixel (%d,%d) changed", x, y)
			}
		}
	}
	if !bytes.Equal(before, src.Pix) {
		t.Fatal("multiple redactions mutated source pixels")
	}
}

// Sensitive glyphs can be carried entirely by alpha: white opaque pixels over
// transparent pixels are still legible after compositing if alpha is unchanged.
func TestIssue50MosaicRedactsAlphaOnlyDetail(t *testing.T) {
	src := solidImage(48, 36, color.RGBA{R: 30, G: 50, B: 70, A: 255})
	selected := image.Rect(12, 12, 36, 24)
	for y := selected.Min.Y; y < selected.Max.Y; y++ {
		for x := selected.Min.X; x < selected.Max.X; x++ {
			pixel := color.RGBA{}
			if (x+y)%2 == 0 {
				pixel = color.RGBA{R: 255, G: 255, B: 255, A: 255}
			}
			src.SetRGBA(x, y, pixel)
		}
	}
	before := append([]byte(nil), src.Pix...)
	got := redactImage(src, []RedactionRect{{X: 0.25, Y: 1.0 / 3, Width: 0.5, Height: 1.0 / 3}})
	for y := 0; y < 36; y++ {
		for x := 0; x < 48; x++ {
			pixel := color.RGBAModel.Convert(got.At(x, y)).(color.RGBA)
			if image.Pt(x, y).In(selected) {
				// This is premultiplied translucent white, not an opaque matte.
				if pixel != (color.RGBA{R: 128, G: 128, B: 128, A: 128}) {
					t.Fatalf("alpha-only detail at (%d,%d) survived: %v, want uniform premultiplied RGBA (128,128,128,128)", x, y, pixel)
				}
			} else if pixel != src.RGBAAt(x, y) {
				t.Fatalf("alpha redaction changed unselected pixel (%d,%d)", x, y)
			}
		}
	}
	if !bytes.Equal(before, src.Pix) {
		t.Fatal("alpha redaction mutated the original source pixels")
	}
}

func issue50PartialAlphaImage(w, h int) *image.NRGBA {
	src := image.NewNRGBA(image.Rect(0, 0, w, h))
	for y := 0; y < h; y++ {
		for x := 0; x < w; x++ {
			src.SetNRGBA(x, y, color.NRGBA{
				R: uint8(23 + x%101), G: uint8(17 + y%61), B: uint8(19 + (x+y)%83),
				A: uint8(1 + (x*3+y*5)%254),
			})
		}
	}
	src.SetNRGBA(20, 20, color.NRGBA{R: 123, G: 45, B: 67, A: 127})
	return src
}

func TestIssue50MosaicPreservesUnselectedPartialAlphaPixels(t *testing.T) {
	src := issue50PartialAlphaImage(96, 72)
	before := append([]byte(nil), src.Pix...)
	selected := image.Rect(0, 0, 12, 12)
	got := redactImage(src, []RedactionRect{{Width: 12.0 / 96, Height: 12.0 / 72}})
	for y := 0; y < 72; y++ {
		for x := 0; x < 96; x++ {
			if image.Pt(x, y).In(selected) {
				continue
			}
			r, g, b, a := got.At(x, y).RGBA()
			oldR, oldG, oldB, oldA := src.At(x, y).RGBA()
			if r != oldR || g != oldG || b != oldB || a != oldA {
				t.Fatalf("unselected partial-alpha pixel (%d,%d) changed: (%d,%d,%d,%d) vs original (%d,%d,%d,%d)", x, y, r, g, b, a, oldR, oldG, oldB, oldA)
			}
		}
	}
	if !bytes.Equal(before, src.Pix) {
		t.Fatal("partial-alpha source pixels were mutated")
	}
}

func TestIssue50MosaicPreservesDistantPartialAlphaPreviewPixels(t *testing.T) {
	src := issue50PartialAlphaImage(96, 72)
	before := append([]byte(nil), src.Pix...)
	for _, scale := range []float64{1, 0.5} {
		style := FrameStyle{Background: "none", Radius: "none", Shadow: "off"}
		baseline := decorateScaled(src, style, scale)
		style.Redactions = []RedactionRect{{Width: 12.0 / 96, Height: 12.0 / 72}}
		got := decorateScaled(src, style, scale)
		g := computeFrame(96, 72, style).scaled(scale)
		ox, oy := g.contentOrigin()
		selected := image.Rect(ox, oy, ox+12, oy+12)
		for y := 0; y < got.Bounds().Dy(); y++ {
			for x := 0; x < got.Bounds().Dx(); x++ {
				if scale == 1 && image.Pt(x, y).In(selected) {
					continue
				}
				// At half scale, this quadrant is beyond the selected source
				// block and the Lanczos filter's support.
				if scale < 1 && (x < ox+12 || y < oy+12 || x >= ox+g.w || y >= oy+g.h) {
					continue
				}
				if got.RGBAAt(x, y) != baseline.RGBAAt(x, y) {
					t.Fatalf("unselected partial-alpha frame pixel (%d,%d) changed at scale %g: %v vs %v", x, y, scale, got.RGBAAt(x, y), baseline.RGBAAt(x, y))
				}
			}
		}
	}
	if !bytes.Equal(before, src.Pix) {
		t.Fatal("partial-alpha source pixels were mutated by frame/preview rendering")
	}
}

func TestIssue50MosaicPreservesOtherDecodedImageTypes(t *testing.T) {
	b := image.Rect(0, 0, 96, 72)
	straight16, premultiplied16 := image.NewNRGBA64(b), image.NewRGBA64(b)
	gray16 := image.NewGray16(b)
	ycc := image.NewYCbCr(b, image.YCbCrSubsampleRatio420)
	cropped := issue50PartialAlphaImage(114, 86).SubImage(image.Rect(9, 7, 105, 79))
	paletted := image.NewPaletted(b, color.Palette{
		color.NRGBA{R: 123, G: 45, B: 67, A: 127},
		color.NRGBA{R: 23, G: 17, B: 19, A: 1},
		color.NRGBA{R: 200, G: 100, B: 50, A: 255},
	})
	for y := 0; y < 72; y++ {
		for x := 0; x < 96; x++ {
			straight16.SetNRGBA64(x, y, color.NRGBA64{
				R: uint16(12345 + x*137), G: uint16(4000 + y*193), B: uint16(5001 + (x+y)*101),
				A: uint16(123 + (x*313+y*509)%65000),
			})
			premultiplied16.SetRGBA64(x, y, color.RGBA64{
				R: uint16(1000 + (x*313+y*109)%20000), G: uint16(500 + (x*97+y*139)%15000),
				B: uint16(100 + (x*199+y*173)%25000), A: uint16(30000 + x + y),
			})
			gray16.SetGray16(x, y, color.Gray16{Y: uint16(7000 + (x+y)*311)})
			paletted.SetColorIndex(x, y, uint8((x+y)%3))
			ycc.Y[ycc.YOffset(x, y)] = uint8(40 + (x*3+y*2)%190)
			ycc.Cb[ycc.COffset(x, y)] = uint8(80 + x%100)
			ycc.Cr[ycc.COffset(x, y)] = uint8(90 + y%100)
		}
	}
	for _, fixture := range []struct {
		name string
		src  image.Image
	}{{"NRGBA64", straight16}, {"RGBA64", premultiplied16}, {"Gray16", gray16}, {"Paletted", paletted}, {"YCbCr", ycc}, {"NRGBA nonzero origin", cropped}} {
		t.Run(fixture.name, func(t *testing.T) {
			before := imagePixelDigest(fixture.src)
			rects := []RedactionRect{{Width: 12.0 / 96, Height: 12.0 / 72}}
			got := redactImage(fixture.src, rects)
			bounds := fixture.src.Bounds()
			for y := bounds.Min.Y; y < bounds.Max.Y; y++ {
				for x := bounds.Min.X; x < bounds.Max.X; x++ {
					if x < bounds.Min.X+12 && y < bounds.Min.Y+12 {
						continue
					}
					r, g, bl, a := got.At(x, y).RGBA()
					oldR, oldG, oldB, oldA := fixture.src.At(x, y).RGBA()
					if r != oldR || g != oldG || bl != oldB || a != oldA {
						t.Fatalf("unselected %s pixel (%d,%d) lost source precision", fixture.name, x, y)
					}
				}
			}
			for _, scale := range []float64{1, 0.5} {
				style := FrameStyle{Background: "none", Radius: "none", Shadow: "off"}
				baseline := decorateScaled(fixture.src, style, scale)
				style.Redactions = rects
				decorated := decorateScaled(fixture.src, style, scale)
				g := computeFrame(96, 72, style).scaled(scale)
				ox, oy := g.contentOrigin()
				for y := oy + 16; y < oy+g.h; y++ {
					for x := ox + 16; x < ox+g.w; x++ {
						if decorated.RGBAAt(x, y) != baseline.RGBAAt(x, y) {
							t.Fatalf("unselected %s frame pixel (%d,%d) changed at scale %g", fixture.name, x, y, scale)
						}
					}
				}
			}
			if imagePixelDigest(fixture.src) != before {
				t.Fatal("source pixels were mutated")
			}
		})
	}
}

func TestIssue50MosaicKeepsPremultipliedTransparencyAndDecoratesRedactedAlpha(t *testing.T) {
	src := image.NewNRGBA(image.Rect(0, 0, 24, 24))
	for y := 0; y < 24; y++ {
		for x := 0; x < 24; x++ {
			pixel := color.NRGBA{R: 255, A: 255}
			switch x % 3 {
			case 1:
				pixel = color.NRGBA{G: 255} // hidden color must not enter the average
			case 2:
				pixel = color.NRGBA{B: 255, A: 128}
			}
			src.SetNRGBA(x, y, pixel)
		}
	}
	before := append([]byte(nil), src.Pix...)
	rects := []RedactionRect{{Width: 0.5, Height: 1}}
	got := redactImage(src, rects)
	// Each twelve-pixel block has equal counts of opaque red, transparent
	// hidden green and half-transparent blue. Average premultiplied channels
	// independently: (255/3, 0, 128/3, (255+128)/3), rounded to eight bits.
	average := color.RGBA{R: 85, B: 43, A: 128}
	reference := image.NewRGBA(src.Bounds())
	for y := 0; y < 24; y++ {
		for x := 0; x < 24; x++ {
			pixel := color.RGBAModel.Convert(got.At(x, y)).(color.RGBA)
			original := color.RGBAModel.Convert(src.At(x, y)).(color.RGBA)
			reference.SetRGBA(x, y, original)
			if x >= 12 {
				if pixel != original {
					t.Fatalf("unselected transparent pixel (%d,%d) changed", x, y)
				}
				continue
			}
			if pixel != average {
				t.Fatalf("premultiplied RGBA block pixel (%d,%d) = %v, want %v without an opaque matte or hidden green", x, y, pixel, average)
			}
			reference.SetRGBA(x, y, average)
		}
	}
	style := FrameStyle{Background: "solid", BGColor: "#d0d8e0", Radius: "none", Ring: true, Shadow: "deep"}
	baseline := decorateScreenshot(src, style)
	expected := decorateScreenshot(reference, style)
	style.Redactions = rects
	decorated := decorateScreenshot(src, style)
	g := computeFrame(24, 24, style)
	ox, oy := g.contentOrigin()
	content := image.Rect(ox, oy, ox+24, oy+24)
	changedShadow := 0
	for y := 0; y < decorated.Bounds().Dy(); y++ {
		for x := 0; x < decorated.Bounds().Dx(); x++ {
			if decorated.RGBAAt(x, y) != expected.RGBAAt(x, y) {
				t.Fatalf("decoration at (%d,%d) did not derive from the redacted alpha blocks", x, y)
			}
			if !image.Pt(x, y).In(content) && decorated.RGBAAt(x, y) != baseline.RGBAAt(x, y) {
				changedShadow++
			}
		}
	}
	if changedShadow == 0 {
		t.Fatal("fixture must distinguish the redacted alpha silhouette from the original shadow")
	}
	if !bytes.Equal(before, src.Pix) {
		t.Fatal("transparent source pixels were mutated")
	}
	transparent := image.NewNRGBA(image.Rect(0, 0, 12, 12))
	for y := 0; y < 12; y++ {
		for x := 0; x < 12; x++ {
			transparent.SetNRGBA(x, y, color.NRGBA{R: 100, G: 255})
		}
	}
	blank := redactImage(transparent, []RedactionRect{{Width: 1, Height: 1}})
	for y := 0; y < 12; y++ {
		for x := 0; x < 12; x++ {
			if pixel := color.RGBAModel.Convert(blank.At(x, y)).(color.RGBA); pixel != (color.RGBA{}) {
				t.Fatalf("fully transparent block became %v at (%d,%d)", pixel, x, y)
			}
		}
	}
}

func TestIssue50RedactionsNormalizeAndClipWithoutMutatingInput(t *testing.T) {
	input := []RedactionRect{
		{X: 0.25, Y: 0.5, Width: 0.5, Height: 0.25},
		{X: -0.25, Y: 0.75, Width: 0.75, Height: 0.5},
		{X: 1.25, Width: 0.5, Height: 0.5},
		{Width: -0.5, Height: 1},
		{Width: 1},
		{X: math.NaN(), Width: 1, Height: 1},
		{Width: math.Inf(1), Height: 1},
		{X: math.MaxFloat64, Width: math.MaxFloat64, Height: 1},
	}
	before := append([]RedactionRect(nil), input...)
	got := normalizeFrameStyle(FrameStyle{Redactions: input}).Redactions
	want := []RedactionRect{
		{X: 0.25, Y: 0.5, Width: 0.5, Height: 0.25},
		{X: 0, Y: 0.75, Width: 0.5, Height: 0.25},
	}
	if !reflect.DeepEqual(got, want) {
		t.Fatalf("normalized redactions = %+v, want %+v", got, want)
	}
	for i, r := range input {
		old := before[i]
		if math.Float64bits(r.X) != math.Float64bits(old.X) || math.Float64bits(r.Y) != math.Float64bits(old.Y) ||
			math.Float64bits(r.Width) != math.Float64bits(old.Width) || math.Float64bits(r.Height) != math.Float64bits(old.Height) {
			t.Fatal("normalization mutated caller-owned rectangles")
		}
	}
	b := image.Rect(-9, 17, 111, 89)
	if pixels := redactionPixels(RedactionRect{X: 0.105, Y: 0.24, Width: 0.102, Height: 0.23}, b); pixels != image.Rect(3, 34, 16, 51) {
		t.Fatalf("fractional bounds = %v, want outward rounding in a nonzero-origin image", pixels)
	}
	src := image.NewRGBA(b)
	for y := b.Min.Y; y < b.Max.Y; y++ {
		for x := b.Min.X; x < b.Max.X; x++ {
			v := uint8((x + y) & 1 * 255)
			src.SetRGBA(x, y, color.RGBA{R: v, G: v, B: v, A: 255})
		}
	}
	redacted := redactImage(src, []RedactionRect{{X: -0.25, Y: 0, Width: 0.75, Height: 0.5}})
	selected := image.Rect(b.Min.X, b.Min.Y, b.Min.X+60, b.Min.Y+36)
	for y := b.Min.Y; y < b.Max.Y; y++ {
		for x := b.Min.X; x < b.Max.X; x++ {
			if image.Pt(x, y).In(selected) {
				if color.RGBAModel.Convert(redacted.At(x, y)).(color.RGBA).R != 128 {
					t.Fatalf("clipped/nonzero-origin pixel (%d,%d) was not averaged", x, y)
				}
			} else if redacted.At(x, y) != src.At(x, y) {
				t.Fatalf("clipping changed unselected pixel (%d,%d)", x, y)
			}
		}
	}
}

func TestIssue50RedactionsPrecedeCornersAndDecorations(t *testing.T) {
	src := issue50SensitiveImage(96, 72)
	style := FrameStyle{Background: "solid", BGColor: "#102a44", Radius: "large", Ring: true, Shadow: "deep", Padding: "roomy", Ratio: "16:9"}
	baseline := decorateScreenshot(src, style)
	style.Redactions = []RedactionRect{{Width: 1, Height: 1}}
	got := decorateScreenshot(src, style)
	g := computeFrame(96, 72, style)
	ox, oy := g.contentOrigin()
	content := image.Rect(ox, oy, ox+96, oy+72)
	if got.RGBAAt(ox, oy) != baseline.RGBAAt(ox, oy) {
		t.Fatal("redaction painted over a rounded content corner")
	}
	if got.RGBAAt(ox+48, oy+36) != (color.RGBA{R: 128, G: 128, B: 128, A: 255}) {
		t.Fatal("full-content redaction did not reach the final decorated pixels")
	}
	for y := 0; y < got.Bounds().Dy(); y++ {
		for x := 0; x < got.Bounds().Dx(); x++ {
			if !image.Pt(x, y).In(content) && got.RGBAAt(x, y) != baseline.RGBAAt(x, y) {
				t.Fatalf("redaction changed background/ring/shadow pixel (%d,%d)", x, y)
			}
		}
	}
}

func TestIssue50PreviewRedactsBeforeResizing(t *testing.T) {
	src := image.NewRGBA(image.Rect(0, 0, 120, 72))
	for y := 0; y < 72; y++ {
		for x := 0; x < 120; x++ {
			src.SetRGBA(x, y, color.RGBA{R: uint8(x * 2), A: 255})
		}
	}
	style := FrameStyle{Background: "none", Radius: "none", Shadow: "off", Redactions: []RedactionRect{{Width: 1, Height: 1}}}
	got := decorateScaled(src, style, 0.5)
	g := computeFrame(120, 72, style).scaled(0.5)
	ox, oy := g.contentOrigin()
	// Source blocks 12..23 and 24..35 average to R=35 and R=59. They
	// remain distinct six-pixel blocks in the half-size preview. Applying a
	// twelve-pixel mosaic after resizing would merge them instead.
	for _, sample := range []struct{ x, want int }{{9, 35}, {15, 59}} {
		if pixel := got.RGBAAt(ox+sample.x, oy+18); abs(int(pixel.R)-sample.want) > 2 || pixel.A != 255 {
			t.Fatalf("scaled mosaic at x=%d = %v, want source-block mean near %d", sample.x, pixel, sample.want)
		}
	}
}

func issue50PreviewImage(t *testing.T, preview DecoratedPreview) image.Image {
	t.Helper()
	comma := strings.IndexByte(preview.Image, ',')
	if comma < 0 {
		t.Fatal("preview is not a data URL")
	}
	raw, err := base64.StdEncoding.DecodeString(preview.Image[comma+1:])
	if err != nil {
		t.Fatal(err)
	}
	img, err := png.Decode(bytes.NewReader(raw))
	if err != nil {
		t.Fatal(err)
	}
	return img
}

func issue50PreviewService(t *testing.T, path string, rawW, rawH int) *AnyPic {
	t.Helper()
	service := newTestService(t)
	item := &Item{ID: 1, Path: path, Name: filepath.Base(path), Dir: filepath.Dir(path), Width: rawW, Height: rawH, Status: statusReady}
	service.items = []*Item{item}
	service.byID[item.ID] = item
	return service
}

func TestIssue50PreviewContentMatchesIntegerCanvas(t *testing.T) {
	path := filepath.Join(t.TempDir(), "scaled.png")
	writePNG(t, path, solidImage(2000, 1000, color.RGBA{R: 120, G: 40, A: 255}))
	service := issue50PreviewService(t, path, 2000, 1000)
	preview, err := service.PreviewDecorated(1, FrameStyle{Background: "none", Radius: "none", Shadow: "off", Padding: "compact"})
	if err != nil {
		t.Fatal(err)
	}
	img := issue50PreviewImage(t, preview)
	b := img.Bounds()
	if max(b.Dx(), b.Dy()) > previewMaxSide {
		t.Fatalf("preview %v exceeds its limit", b)
	}
	c := preview.Content
	if c.Width <= 0 || c.Height <= 0 || c.X < 0 || c.Y < 0 || c.X+c.Width > 1 || c.Y+c.Height > 1 {
		t.Fatalf("preview content outside canvas: %+v", c)
	}
	for _, pixels := range []float64{c.X * float64(b.Dx()), c.Y * float64(b.Dy()), c.Width * float64(b.Dx()), c.Height * float64(b.Dy())} {
		if math.Abs(pixels-math.Round(pixels)) > 1e-8 {
			t.Fatalf("content geometry %.8f pixels does not match the integer rendered canvas", pixels)
		}
	}
	left, top := int(math.Round(c.X*float64(b.Dx()))), int(math.Round(c.Y*float64(b.Dy())))
	if _, _, _, alpha := img.At(left-1, top+b.Dy()/4).RGBA(); alpha != 0 {
		t.Fatal("content left boundary does not match transparent preview padding")
	}
	if _, _, _, alpha := img.At(left, top+b.Dy()/4).RGBA(); alpha != 65535 {
		t.Fatal("content left boundary does not match the first source pixel")
	}
}

func TestIssue50PreviewUsesOrientedSourceCoordinates(t *testing.T) {
	path := filepath.Join(t.TempDir(), "oriented.jpg")
	writeJPEGWithEXIFAndICC(t, path, issue50SensitiveImage(96, 72), 100, 6, nil)
	service := issue50PreviewService(t, path, 96, 72) // raw dimensions must not drive input mapping
	style := FrameStyle{Background: "none", Radius: "none", Shadow: "off"}
	baseline, err := service.PreviewDecorated(1, style)
	if err != nil {
		t.Fatal(err)
	}
	style.Redactions = []RedactionRect{{X: 0.25, Y: 0.25, Width: 0.5, Height: 0.5}}
	preview, err := service.PreviewDecorated(1, style)
	if err != nil {
		t.Fatal(err)
	}
	img, before := issue50PreviewImage(t, preview), issue50PreviewImage(t, baseline)
	b := img.Bounds()
	c := preview.Content
	w, h := int(math.Round(c.Width*float64(b.Dx()))), int(math.Round(c.Height*float64(b.Dy())))
	if w != 72 || h != 96 {
		t.Fatalf("EXIF-6 source bounds = %dx%d, want rotated 72x96", w, h)
	}
	ox, oy := int(math.Round(c.X*float64(b.Dx()))), int(math.Round(c.Y*float64(b.Dy())))
	selected := image.Rect(ox+18, oy+24, ox+54, oy+72)
	for y := 0; y < b.Dy(); y++ {
		for x := 0; x < b.Dx(); x++ {
			pixel, old := color.RGBAModel.Convert(img.At(x, y)).(color.RGBA), color.RGBAModel.Convert(before.At(x, y)).(color.RGBA)
			if image.Pt(x, y).In(selected) {
				if pixel == old || pixel.R < 120 || pixel.R > 135 {
					t.Fatalf("oriented selected pixel (%d,%d) stayed sharp: %v", x, y, pixel)
				}
			} else if pixel != old {
				t.Fatalf("oriented unselected pixel (%d,%d) changed", x, y)
			}
		}
	}
	f, err := os.Open(path)
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	original, err := decodeImage(f, true)
	if err != nil || original.Bounds().Dx() != 72 || original.Bounds().Dy() != 96 {
		t.Fatalf("source fixture orientation did not survive: %v", err)
	}
}

func TestIssue50ThinPreviewKeepsSelectableContent(t *testing.T) {
	for _, size := range []image.Point{{X: 1, Y: 4000}, {X: 4000, Y: 1}} {
		t.Run(size.String(), func(t *testing.T) {
			path := filepath.Join(t.TempDir(), "strip.png")
			writePNG(t, path, solidImage(size.X, size.Y, color.RGBA{R: 160, A: 255}))
			service := issue50PreviewService(t, path, size.X, size.Y)
			preview, err := service.PreviewDecorated(1, FrameStyle{Background: "none", Radius: "none", Shadow: "off"})
			if err != nil {
				t.Fatal(err)
			}
			b := issue50PreviewImage(t, preview).Bounds()
			w, h := math.Round(preview.Content.Width*float64(b.Dx())), math.Round(preview.Content.Height*float64(b.Dy()))
			if w < 1 || h < 1 {
				t.Fatalf("content %gx%g cannot be selected despite imaging.Resize retaining at least one pixel", w, h)
			}
		})
	}
}
