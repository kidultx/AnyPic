package main

import (
	"encoding/binary"
	"fmt"
	"image"
	"os"
	"path/filepath"
	"strings"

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
	img, err := heic.Decode(f)
	if err != nil {
		return nil, fmt.Errorf("HEIC: %w", err)
	}
	return img, nil
}

func decodeImageConfig(f *os.File) (image.Config, string, error) {
	if isHEICFile(f) {
		cfg, err := heic.DecodeConfig(f)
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
