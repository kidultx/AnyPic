package main

import (
	"encoding/binary"
	"fmt"
	"image"
	"io"
	"os"
	"path/filepath"
	"strings"

	"github.com/disintegration/imaging"
	"github.com/gen2brain/h265/heic"
)

func isHEICPath(path string) bool {
	switch strings.ToLower(filepath.Ext(path)) {
	case ".heic", ".heif":
		return true
	}
	return false
}

// HEIF may use the generic mif1 brand instead of heic. Sniff compatible
// brands too, without mistaking AVIF (another HEIF container) for HEVC.
func isHEICFile(f *os.File) bool {
	var head [256]byte
	n, _ := f.ReadAt(head[:], 0)
	if n < 16 || string(head[4:8]) != "ftyp" {
		return false
	}
	size := min(int(binary.BigEndian.Uint32(head[:4])), n)
	hevc := false
	for p := 8; p+4 <= size; p += 4 {
		if p == 12 { // minor version, not a compatible brand
			continue
		}
		switch string(head[p : p+4]) {
		case "avif", "avis":
			return false
		case "heic", "heix", "hevc", "hevx", "mif1", "msf1":
			hevc = true
		}
	}
	return hevc
}

func decodeHEIC(f *os.File) (image.Image, error) {
	meta := readHEICMetadata(f)
	if meta.sequence {
		return nil, fmt.Errorf("HEIC: image sequences are not supported")
	}
	if meta.protected {
		return nil, fmt.Errorf("HEIC: protected/encrypted items are not supported")
	}
	if _, err := f.Seek(0, io.SeekStart); err != nil {
		return nil, fmt.Errorf("HEIC: %w", err)
	}
	// h265 defaults AutoRotate to false. Apply the container transforms for
	// both ordinary photos and auxiliary alpha; the queue already runs up to
	// three images concurrently, so each decoder stays on one thread (#54).
	img, err := heic.Decode(f, heic.Options{AutoRotate: true, Threads: 1})
	if err != nil {
		return nil, fmt.Errorf("HEIC: %w", err)
	}
	// The decoder applies HEIF irot/imir, but ignores an EXIF-only
	// orientation. Container transforms take precedence; never rotate twice.
	if !meta.transformed {
		img = orientHEICImage(img, heicEXIFOrientation(meta.exif))
	}
	return img, nil
}

func orientHEICImage(img image.Image, orientation int) image.Image {
	if src, ok := img.(*image.NRGBA64); ok && orientation >= 2 && orientation <= 8 {
		// imaging's transforms return 8-bit NRGBA. Preserve all eight bytes of
		// high-bit-depth HEIC pixels, including transparent RGB, instead (#54).
		b := src.Bounds()
		w, h := b.Dx(), b.Dy()
		dw, dh := w, h
		if orientation >= 5 {
			dw, dh = h, w
		}
		dst := image.NewNRGBA64(image.Rect(0, 0, dw, dh))
		for y := range h {
			for x := range w {
				dx, dy := x, y
				switch orientation {
				case 2:
					dx = w - 1 - x
				case 3:
					dx, dy = w-1-x, h-1-y
				case 4:
					dy = h - 1 - y
				case 5:
					dx, dy = y, x
				case 6:
					dx, dy = h-1-y, x
				case 7:
					dx, dy = h-1-y, w-1-x
				case 8:
					dx, dy = y, w-1-x
				}
				from := src.PixOffset(b.Min.X+x, b.Min.Y+y)
				to := dst.PixOffset(dx, dy)
				copy(dst.Pix[to:to+8], src.Pix[from:from+8])
			}
		}
		return dst
	}
	switch orientation {
	case 2:
		return imaging.FlipH(img)
	case 3:
		return imaging.Rotate180(img)
	case 4:
		return imaging.FlipV(img)
	case 5:
		return imaging.Transpose(img)
	case 6:
		return imaging.Rotate270(img)
	case 7:
		return imaging.Transverse(img)
	case 8:
		return imaging.Rotate90(img)
	}
	return img
}

func decodeImageConfig(f *os.File) (image.Config, string, error) {
	if isHEICFile(f) {
		meta := readHEICMetadata(f)
		if meta.sequence {
			return image.Config{}, "heic", fmt.Errorf("HEIC: image sequences are not supported")
		}
		if meta.protected {
			return image.Config{}, "heic", fmt.Errorf("HEIC: protected/encrypted items are not supported")
		}
		if _, err := f.Seek(0, io.SeekStart); err != nil {
			return image.Config{}, "heic", err
		}
		cfg, err := heic.DecodeConfig(f)
		// h265 reports storage dimensions. A 90°/270° container rotation swaps
		// them; a mirror or 180° rotation does not. EXIF applies only when the
		// container has no non-identity transform, as in decodeHEIC (#54).
		if meta.rotation&1 != 0 || !meta.transformed && heicEXIFOrientation(meta.exif) >= 5 {
			cfg.Width, cfg.Height = cfg.Height, cfg.Width
		}
		return cfg, "heic", err
	}
	return image.DecodeConfig(f)
}

func imageDecodeFailure(err error, heicInput bool) compressionError {
	failure := compressionError{reason: ReasonDecodeCorrupt}
	if heicInput || strings.HasPrefix(err.Error(), "HEIC:") {
		failure.detail = err.Error()
		if !strings.HasPrefix(failure.detail, "HEIC:") {
			failure.detail = "HEIC: " + failure.detail
		}
	}
	return failure
}
