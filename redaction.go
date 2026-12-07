package main

import (
	"image"
	"image/color"
	"math"

	"github.com/disintegration/imaging"
)

// RedactionRect is normalized to 0..1. FrameStyle rectangles refer to the
// decoded, orientation-corrected source; preview Content refers to its canvas.
type RedactionRect struct {
	X      float64 `json:"x"`
	Y      float64 `json:"y"`
	Width  float64 `json:"width"`
	Height float64 `json:"height"`
}

// DecoratedPreview tells the page exactly where source pixels sit inside the
// rendered canvas, including padding, aspect-ratio expansion and rounding.
type DecoratedPreview struct {
	Image   string        `json:"image"`
	Content RedactionRect `json:"content"`
}

// The oriented source determines the privacy scale, before any preview resize.
// bun run generate translates this function into the browser demo's helper;
// keep the formula here rather than maintaining a second TypeScript version.
func redactionBlockSize(w, h int) int {
	return max(12, int(math.Round(float64(min(w, h))/45)))
}

// redactedImage overlays only selected pixels. Delegating all other colors to
// the source avoids quantizing straight-alpha or sixteen-bit source pixels to
// an eight-bit premultiplied buffer before the renderer needs to convert them.
type redactedImage struct {
	source   image.Image
	bounds   image.Rectangle
	pixels   *image.RGBA
	selected []uint64 // one bit per source pixel
}

func (img *redactedImage) ColorModel() color.Model { return img.source.ColorModel() }
func (img *redactedImage) Bounds() image.Rectangle { return img.bounds }
func (img *redactedImage) At(x, y int) color.Color {
	if image.Pt(x, y).In(img.bounds) {
		i := (y-img.bounds.Min.Y)*img.bounds.Dx() + x - img.bounds.Min.X
		if img.selected[i/64]&(uint64(1)<<uint(i%64)) != 0 {
			return img.pixels.RGBAAt(x, y)
		}
	}
	return img.source.At(x, y)
}

func (img *redactedImage) set(x, y int, pixel color.RGBA) {
	i := (y-img.bounds.Min.Y)*img.bounds.Dx() + x - img.bounds.Min.X
	img.selected[i/64] |= uint64(1) << uint(i%64)
	img.pixels.SetRGBA(x, y, pixel)
}

// imaging has native scanners for straight-alpha and sixteen-bit image types.
// Its generic scanner would first premultiply and unpremultiply untouched
// colors through At, losing low-alpha precision. Keep the original scanner's
// exact eight-bit resize input, then overlay only the selected block colors.
func redactionResizeSource(src image.Image) image.Image {
	redacted, ok := src.(*redactedImage)
	if !ok {
		return src
	}
	out := imaging.Clone(redacted.source)
	area := redacted.pixels.Bounds()
	for y := area.Min.Y; y < area.Max.Y; y++ {
		for x := area.Min.X; x < area.Max.X; x++ {
			i := (y-redacted.bounds.Min.Y)*redacted.bounds.Dx() + x - redacted.bounds.Min.X
			if redacted.selected[i/64]&(uint64(1)<<uint(i%64)) == 0 {
				continue
			}
			pixel := color.NRGBAModel.Convert(redacted.pixels.RGBAAt(x, y)).(color.NRGBA)
			out.SetNRGBA(x-redacted.bounds.Min.X, y-redacted.bounds.Min.Y, pixel)
		}
	}
	return out
}

func normalizeRedactions(rects []RedactionRect) []RedactionRect {
	var out []RedactionRect
	for _, r := range rects {
		if !finiteRedaction(r) || r.Width <= 0 || r.Height <= 0 {
			continue
		}
		left, top := clamp01(r.X), clamp01(r.Y)
		right, bottom := clamp01(r.X+r.Width), clamp01(r.Y+r.Height)
		if right <= left || bottom <= top {
			continue
		}
		out = append(out, RedactionRect{X: left, Y: top, Width: right - left, Height: bottom - top})
	}
	return out
}

func finiteRedaction(r RedactionRect) bool {
	for _, v := range [...]float64{r.X, r.Y, r.Width, r.Height, r.X + r.Width, r.Y + r.Height} {
		if math.IsNaN(v) || math.IsInf(v, 0) {
			return false
		}
	}
	return true
}

func redactionPixels(r RedactionRect, b image.Rectangle) image.Rectangle {
	return image.Rect(
		b.Min.X+int(math.Floor(snapRedactionPixel(r.X*float64(b.Dx())))),
		b.Min.Y+int(math.Floor(snapRedactionPixel(r.Y*float64(b.Dy())))),
		b.Min.X+int(math.Ceil(snapRedactionPixel((r.X+r.Width)*float64(b.Dx())))),
		b.Min.Y+int(math.Ceil(snapRedactionPixel((r.Y+r.Height)*float64(b.Dy())))),
	).Intersect(b)
}

// Normalized pointer coordinates can turn an integral edge into 23.999… or
// 72.000…; remove only floating-point noise before covering whole pixels.
func snapRedactionPixel(value float64) float64 {
	nearest := math.Round(value)
	if math.Abs(value-nearest) < 1e-9 {
		return nearest
	}
	return value
}

// redactImage averages source-size-adaptive blocks inside each rectangle.
// Every block samples the immutable source, including overlapping rectangles,
// and only selected pixels are written. All premultiplied RGBA channels, including
// alpha, are averaged: detail carried only by transparency is redacted too,
// fully transparent blocks stay transparent, and no opaque matte is introduced.
func redactImage(src image.Image, rects []RedactionRect) image.Image {
	rects = normalizeRedactions(rects)
	if len(rects) == 0 || src.Bounds().Empty() {
		return src
	}
	b := src.Bounds()
	blockSize := redactionBlockSize(b.Dx(), b.Dy())
	areas := make([]image.Rectangle, 0, len(rects))
	var coverage image.Rectangle
	for _, r := range rects {
		area := redactionPixels(r, b)
		if !area.Empty() {
			areas = append(areas, area)
			coverage = coverage.Union(area)
		}
	}
	if len(areas) == 0 {
		return src
	}
	out := &redactedImage{
		source: src, bounds: b, pixels: image.NewRGBA(coverage),
		selected: make([]uint64, (b.Dx()*b.Dy()+63)/64),
	}
	for _, area := range areas {
		for by := area.Min.Y; by < area.Max.Y; by += blockSize {
			for bx := area.Min.X; bx < area.Max.X; bx += blockSize {
				block := image.Rect(bx, by, min(bx+blockSize, area.Max.X), min(by+blockSize, area.Max.Y))
				var sumR, sumG, sumB, sumA uint64
				for y := block.Min.Y; y < block.Max.Y; y++ {
					for x := block.Min.X; x < block.Max.X; x++ {
						r, g, bl, a := src.At(x, y).RGBA()
						sumR += uint64(r)
						sumG += uint64(g)
						sumB += uint64(bl)
						sumA += uint64(a)
					}
				}
				denominator := uint64(block.Dx()*block.Dy()) * 257
				channel := func(sum uint64) uint8 { return uint8((sum + denominator/2) / denominator) }
				pixel := color.RGBA{R: channel(sumR), G: channel(sumG), B: channel(sumB), A: channel(sumA)}
				for y := block.Min.Y; y < block.Max.Y; y++ {
					for x := block.Min.X; x < block.Max.X; x++ {
						out.set(x, y, pixel)
					}
				}
			}
		}
	}
	return out
}

func previewContentRect(g frameGeometry, b image.Rectangle) RedactionRect {
	ox, oy := g.contentOrigin()
	return RedactionRect{
		X: float64(ox) / float64(b.Dx()), Y: float64(oy) / float64(b.Dy()),
		// imaging.Resize preserves at least one pixel even when a very thin
		// source dimension rounds to zero in the scaled geometry.
		Width: float64(max(1, g.w)) / float64(b.Dx()), Height: float64(max(1, g.h)) / float64(b.Dy()),
	}
}
