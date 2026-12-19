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
	alphaheic "github.com/gen2brain/h265/heic"
	"github.com/gen2brain/heic"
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
	var img image.Image
	var err error
	if meta.alpha {
		// heic v0.7.2's WASM corrupts the auxiliary monochrome alpha plane
		// (#51's ImageIO-verified fixture). Keep this exception local to
		// HEICs with alpha; ordinary photos retain libheif/wasm2go decoding.
		img, err = alphaheic.Decode(f, alphaheic.Options{AutoRotate: true, Threads: 1})
	} else {
		img, err = heic.Decode(f)
	}
	if err != nil {
		return nil, fmt.Errorf("HEIC: %w", err)
	}
	// Both backends apply HEIF irot/imir themselves, but ignore an EXIF-only
	// orientation. Container transforms take precedence; never rotate twice.
	if !meta.transformed {
		img = orientHEICImage(img, heicEXIFOrientation(meta.exif))
	}
	return img, nil
}

func orientHEICImage(img image.Image, orientation int) image.Image {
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
		if !meta.transformed && heicEXIFOrientation(meta.exif) >= 5 {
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
