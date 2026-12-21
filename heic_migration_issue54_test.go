package main

import (
	"bytes"
	"encoding/binary"
	"image"
	"image/color"
	"image/png"
	"math"
	"os"
	"path/filepath"
	"testing"
)

// #54 reuses #51's real HEVC bitstream. Only a recorded primary-image
// property and EXIF Orientation change; this is not an invented HEIC image.
func issue54TransformFile(t *testing.T, property string, value byte, exif uint16) string {
	t.Helper()
	data, err := os.ReadFile(issue51Fixture("orientation-1.heic"))
	if err != nil {
		t.Fatal(err)
	}
	pos := bytes.Index(data, []byte{0, 0, 0, 9, 'i', 'r', 'o', 't', 0})
	if pos < 0 || len(property) != 4 || binary.BigEndian.Uint16(data[1160:1162]) != 1 {
		t.Fatal("recorded fixture property or EXIF field changed")
	}
	copy(data[pos+4:pos+8], property)
	data[pos+8] = value
	binary.BigEndian.PutUint16(data[1160:1162], exif)
	path := filepath.Join(t.TempDir(), "transform.heic")
	if err := os.WriteFile(path, data, 0o600); err != nil {
		t.Fatal(err)
	}
	return path
}

func TestIssue54HEICConfigFollowsContainerOrientation(t *testing.T) {
	cases := []struct {
		name, property string
		value          byte
		exif           uint16
		w, h           int
	}{
		{"identity", "irot", 0, 1, 320, 240},
		{"exif-only", "irot", 0, 6, 240, 320},
		{"quarter-turn", "irot", 1, 1, 240, 320},
		{"half-turn-over-exif", "irot", 2, 6, 320, 240},
		{"three-quarter-turn-over-exif", "irot", 3, 6, 240, 320},
		{"mirror-horizontal-axis-over-exif", "imir", 0, 6, 320, 240},
		{"mirror-vertical-axis-over-exif", "imir", 1, 6, 320, 240},
	}
	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			path := issue54TransformFile(t, tc.property, tc.value, tc.exif)
			f, err := os.Open(path)
			if err != nil {
				t.Fatal(err)
			}
			defer f.Close()
			cfg, format, err := decodeImageConfig(f)
			if err != nil || format != "heic" || cfg.Width != tc.w || cfg.Height != tc.h {
				t.Fatalf("config = %+v %s %v; want %dx%d", cfg, format, err, tc.w, tc.h)
			}
			img := issue51Decode(t, path)
			if b := img.Bounds(); b.Dx() != tc.w || b.Dy() != tc.h {
				t.Fatalf("pixels = %v; want %dx%d", b, tc.w, tc.h)
			}
		})
	}
	for _, tc := range []struct {
		name string
		w, h int
	}{
		{"portrait-orientation-6.heic", 240, 320},
		{"iphone-portrait-12mp.heic", 3024, 4032},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f, err := os.Open(issue51Fixture(tc.name))
			if err != nil {
				t.Fatal(err)
			}
			defer f.Close()
			cfg, format, err := decodeImageConfig(f)
			if err != nil || format != "heic" || cfg.Width != tc.w || cfg.Height != tc.h {
				t.Fatalf("portrait config = %+v %s %v; want %dx%d", cfg, format, err, tc.w, tc.h)
			}
		})
	}
}

// No real 10-bit HEIC was supplied. This synthetic NRGBA64 image tests the
// downstream representation only, including low bits and transparent RGB.
func issue54WideImage() *image.NRGBA64 {
	full := image.NewNRGBA64(image.Rect(0, 0, 6, 5))
	for y := range 5 {
		for x := range 6 {
			full.SetNRGBA64(x, y, color.NRGBA64{
				R: uint16(1000 + x*311 + y*73), G: uint16(20000 + x*19 + y*163),
				B: uint16(40000 + x*97 + y*41), A: []uint16{0, 0x807f, 0xffff}[x%3],
			})
		}
	}
	return full.SubImage(image.Rect(1, 1, 5, 4)).(*image.NRGBA64)
}

func TestIssue54NRGBA64EXIFPreservesLowBits(t *testing.T) {
	src := issue54WideImage()
	w, h := src.Bounds().Dx(), src.Bounds().Dy()
	// The expected table addresses source coordinates from each destination;
	// it does not use imaging or the production transform.
	cases := []struct {
		orientation int
		w, h        int
		source      func(int, int) (int, int)
	}{
		{1, w, h, func(x, y int) (int, int) { return x, y }},
		{2, w, h, func(x, y int) (int, int) { return w - 1 - x, y }},
		{3, w, h, func(x, y int) (int, int) { return w - 1 - x, h - 1 - y }},
		{4, w, h, func(x, y int) (int, int) { return x, h - 1 - y }},
		{5, h, w, func(x, y int) (int, int) { return y, x }},
		{6, h, w, func(x, y int) (int, int) { return y, h - 1 - x }},
		{7, h, w, func(x, y int) (int, int) { return w - 1 - y, h - 1 - x }},
		{8, h, w, func(x, y int) (int, int) { return w - 1 - y, x }},
	}
	for _, tc := range cases {
		t.Run(string(rune('0'+tc.orientation)), func(t *testing.T) {
			img := orientHEICImage(src, tc.orientation)
			got, ok := img.(*image.NRGBA64)
			if !ok {
				t.Fatalf("EXIF transform reduced NRGBA64 to %T", img)
			}
			b := got.Bounds()
			if b.Dx() != tc.w || b.Dy() != tc.h {
				t.Fatalf("bounds = %v; want %dx%d", b, tc.w, tc.h)
			}
			for y := range tc.h {
				for x := range tc.w {
					sx, sy := tc.source(x, y)
					want := src.NRGBA64At(src.Rect.Min.X+sx, src.Rect.Min.Y+sy)
					if pixel := got.NRGBA64At(b.Min.X+x, b.Min.Y+y); pixel != want {
						t.Fatalf("pixel (%d,%d) = %+v; want %+v", x, y, pixel, want)
					}
				}
			}
		})
	}
}

func TestIssue54NRGBA64PNGAndAlpha(t *testing.T) {
	src := issue54WideImage()
	if !imageHasAlpha(src, "HEIC") {
		t.Fatal("NRGBA64 partial transparency was missed")
	}
	data, err := encodeStill(src, "PNG", 82)
	if err != nil || !losslessPixelsEqual(src, data) {
		t.Fatalf("16-bit PNG changed pixels: %v", err)
	}
	if data[24] != 16 {
		t.Fatalf("PNG bit depth = %d; want 16", data[24])
	}
	decoded, err := png.Decode(bytes.NewReader(data))
	if err != nil {
		t.Fatal(err)
	}
	if score, measured := ssimScore(src, decoded); !measured || score != 1 {
		t.Fatalf("identical NRGBA64 SSIM = %g, measured=%v", score, measured)
	}
	// A low-bit-only change must be caught, even when the top eight bits match.
	changed := issue54WideImage()
	changed.Pix[1] ^= 1
	bad, err := encodeStill(changed, "PNG", 82)
	if err != nil || losslessPixelsEqual(src, bad) {
		t.Fatalf("16-bit pixel guard missed a low-bit change: %v", err)
	}
}

func TestIssue54HEICPixelAndPNGRegression(t *testing.T) {
	img := issue51Decode(t, issue51Fixture("portrait-orientation-6.heic"))
	f, err := os.Open(filepath.Join("testdata", "issue-54", "portrait-wasm2go.png"))
	if err != nil {
		t.Fatal(err)
	}
	defer f.Close()
	old, err := png.Decode(f)
	if err != nil {
		t.Fatal(err)
	}
	if img.Bounds() != old.Bounds() {
		t.Fatalf("decoder bounds differ: %v vs %v", img.Bounds(), old.Bounds())
	}
	var total float64
	var maxDiff uint32
	for y := range img.Bounds().Dy() {
		for x := range img.Bounds().Dx() {
			ar, ag, ab, aa := img.At(x, y).RGBA()
			br, bg, bb, ba := old.At(x, y).RGBA()
			if aa != ba {
				t.Fatalf("decoder alpha changed at (%d,%d)", x, y)
			}
			for _, diff := range []float64{math.Abs(float64(ar>>8) - float64(br>>8)), math.Abs(float64(ag>>8) - float64(bg>>8)), math.Abs(float64(ab>>8) - float64(bb>>8))} {
				total += diff
				maxDiff = max(maxDiff, uint32(diff))
			}
		}
	}
	mean := total / float64(img.Bounds().Dx()*img.Bounds().Dy()*3)
	meanRGBA := mean * 3 / 4 // The supplied report averages unchanged alpha too.
	score, measured := ssimScore(img, old)
	t.Logf("h265 vs old wasm2go: mean RGB=%.6f/255 mean RGBA=%.6f/255 max=%d/255 SSIM=%.8f", mean, meanRGBA, maxDiff, score)
	// Use AnyPic's existing near-identical SSIM tier; do not loosen it for
	// a dependency migration. Match the supplied report's RGBA mean bound,
	// and report RGB separately instead of claiming its mean is below 1.
	if !measured || score < 0.98 || meanRGBA >= 1 {
		t.Fatalf("decoder colour regression: mean=%g max=%d SSIM=%g measured=%v", mean, maxDiff, score, measured)
	}
	data, err := encodeStill(img, "PNG", 82)
	if err != nil || !losslessPixelsEqual(img, data) {
		t.Fatalf("PNG did not preserve h265's actual pixels: %v", err)
	}
}

func TestIssue54NRGBA64QueuePreviewAndExport(t *testing.T) {
	// A real 10-bit HEIC is unavailable: use PNG only to carry the synthetic
	// NRGBA64 through the downstream queue, encoder, preview and export.
	src := issue54WideImage()
	path := filepath.Join(t.TempDir(), "wide.png")
	f, err := os.Create(path)
	if err != nil {
		t.Fatal(err)
	}
	enc := png.Encoder{CompressionLevel: png.NoCompression}
	err = enc.Encode(f, src)
	f.Close()
	if err != nil {
		t.Fatal(err)
	}
	a := newTestService(t)
	t.Cleanup(a.Cleanup)
	added, err := a.AddPaths([]string{path})
	if err != nil || added.Added != 1 {
		t.Fatalf("NRGBA64 queue = %+v, %v", added, err)
	}
	waitFor(t, "NRGBA64 thumbnail", func() bool { return a.State().Items[0].Thumb != "" })
	if err := a.Compress(defaultSettings()); err != nil {
		t.Fatal(err)
	}
	waitFor(t, "NRGBA64 compression", func() bool { return !a.State().Batch.Running })
	item := a.State().Items[0]
	if !item.completed() || item.Outcome.OutputFormat != "PNG" || !item.Outcome.HasAlpha {
		t.Fatalf("NRGBA64 outcome = %+v", item)
	}
	if _, err := a.Preview(item.ID); err != nil {
		t.Fatalf("NRGBA64 preview: %v", err)
	}
	export, err := a.ExportProcessed([]int64{item.ID})
	if err != nil || export.Count != 1 {
		t.Fatalf("NRGBA64 export = %+v, %v", export, err)
	}
	data, err := os.ReadFile(export.Paths[0])
	if err != nil || !losslessPixelsEqual(src, data) || data[24] != 16 {
		t.Fatalf("export lost 16-bit pixels: %v", err)
	}
}

func TestIssue54NRGBA64ResizeAndLossyEncoders(t *testing.T) {
	src := issue54WideImage()
	resized := scaleTo(src, 2, 2) // imaging uses its supported 8-bit working image.
	if b := resized.Bounds(); b.Dx() != 2 || b.Dy() != 2 || !imageHasAlpha(resized, "HEIC") {
		t.Fatalf("NRGBA64 resize lost bounds or transparency: %v", b)
	}
	data, err := encodeStill(resized, "PNG", 82)
	if err != nil || !losslessPixelsEqual(resized, data) {
		t.Fatalf("resized PNG changed encoder input pixels: %v", err)
	}
	// JPG/WebP are 8-bit output paths. Verify that an opaque NRGBA64 can be
	// handed directly to them without an unsupported-type failure.
	for y := src.Rect.Min.Y; y < src.Rect.Max.Y; y++ {
		for x := src.Rect.Min.X; x < src.Rect.Max.X; x++ {
			pixel := src.NRGBA64At(x, y)
			pixel.A = 0xffff
			src.SetNRGBA64(x, y, pixel)
		}
	}
	if imageHasAlpha(src, "HEIC") {
		t.Fatal("opaque NRGBA64 falsely reported transparency")
	}
	for _, format := range []string{"JPEG", "WEBP"} {
		t.Run(format, func(t *testing.T) {
			data, err := encodeStill(src, format, 82)
			if err != nil {
				t.Fatal(err)
			}
			decoded, _, err := image.Decode(bytes.NewReader(data))
			if err != nil || decoded.Bounds().Dx() != src.Rect.Dx() || decoded.Bounds().Dy() != src.Rect.Dy() {
				t.Fatalf("NRGBA64 lossy output: %v", err)
			}
			if score, measured := ssimScore(src, normalizeDecodedImage(decoded)); !measured || math.IsNaN(score) {
				t.Fatalf("NRGBA64 SSIM failed: %g, %v", score, measured)
			}
		})
	}
}
