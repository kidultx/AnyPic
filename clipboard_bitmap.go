package main

import (
	"bytes"
	"errors"
	"image"
	"image/color"
	"image/png"
	"time"

	"github.com/disintegration/imaging"
)

const (
	clipboardBitmapMaxBytes = 50 << 20
	clipboardBitmapMaxTime  = 200 * time.Millisecond
)

var (
	errClipboardBitmapMemory = errors.New("clipboard bitmap memory budget exceeded")
	errClipboardBitmapTime   = errors.New("clipboard bitmap time budget exceeded")
)

type clipboardBitmapBudget struct {
	maxBytes int64
	maxTime  time.Duration
	now      func() time.Time
}

// Estimate additional image/row/native buffers and six encoded-byte copies,
// not merely the compressed size. A small 4K PNG can need >50 MiB for Windows
// DIB consumers. Check dimensions before decoding, including 16-bit and Adam7
// buffers; do not defer expensive encoding to a main-thread provider.
func prepareClipboardBitmap(data []byte, budget clipboardBitmapBudget) (bitmap []byte, omitted string) {
	start := budget.now()
	config, _, err := image.DecodeConfig(bytes.NewReader(data))
	if err != nil || config.Width <= 0 || config.Height <= 0 {
		return nil, "unavailable"
	}
	isPNG := bytes.HasPrefix(data, pngSignature)
	maxEncoded := clipboardBitmapEncodedLimit(config, data, isPNG, budget.maxBytes)
	if maxEncoded <= 0 {
		return nil, "memory"
	}
	if budget.now().Sub(start) > budget.maxTime {
		return nil, "time"
	}
	if isPNG {
		if int64(len(data)) > maxEncoded {
			return nil, "memory"
		}
		return data, "" // PNG already is the required representation; no re-encode.
	}
	img, err := imaging.Decode(bytes.NewReader(data), imaging.AutoOrientation(true))
	if budget.now().Sub(start) > budget.maxTime {
		return nil, "time"
	}
	if err != nil {
		img, err = decodeJPEGTIFF(bytes.NewReader(data))
	}
	if budget.now().Sub(start) > budget.maxTime {
		return nil, "time"
	}
	if err != nil {
		return nil, "unavailable"
	}
	img = normalizeDecodedImage(img)
	writer := clipboardBitmapWriter{budget: budget, start: start, maxEncoded: maxEncoded}
	// Fast lossless encoding keeps the browser representation responsive; it
	// never changes the independently retained compressed file's exact bytes.
	encoder := png.Encoder{CompressionLevel: png.BestSpeed}
	err = encoder.Encode(&writer, img)
	if errors.Is(err, errClipboardBitmapMemory) {
		return nil, "memory"
	}
	if errors.Is(err, errClipboardBitmapTime) || budget.now().Sub(start) > budget.maxTime {
		return nil, "time"
	}
	if err != nil {
		return nil, "unavailable"
	}
	return writer.Bytes(), ""
}

func clipboardBitmapEncodedLimit(config image.Config, data []byte, isPNG bool, limit int64) int64 {
	decodedBytes := int64(4)
	switch config.ColorModel.Convert(color.NRGBA64{}).(type) {
	case color.RGBA64, color.NRGBA64, color.Gray16, color.Alpha16:
		decodedBytes = 8
	}
	// PNG can be reused. Other formats need room for an oriented 4-byte clone
	// as well as decoding and the DIB/native buffers. An interlaced PNG also
	// keeps a decoded pass image while assembling the full image.
	pixelBytes := decodedBytes + 8
	if !isPNG {
		pixelBytes += 4
	} else if len(data) > 28 && data[28] == 1 {
		pixelBytes += decodedBytes
	}
	// Two full-width filter rows, plus fixed encoder/decoder bookkeeping.
	// Reject before each multiplication so untrusted headers cannot overflow.
	remaining := limit - 64*1024
	width, height := int64(config.Width), int64(config.Height)
	rowWidth := width
	if !isPNG {
		rowWidth = max(width, height)
	} // EXIF may rotate before PNG encoding.
	if remaining <= 2 || rowWidth > (remaining-2)/(2*decodedBytes) {
		return 0
	}
	remaining -= 2*decodedBytes*rowWidth + 2
	if width > remaining/pixelBytes/height {
		return 0
	}
	remaining -= width * height * pixelBytes
	return remaining / 6
}

// PNG writes in chunks. Stop allocating/encoding after either budget is
// crossed, without spawning an abandoned encoding goroutine per copy.
type clipboardBitmapWriter struct {
	bytes.Buffer
	budget     clipboardBitmapBudget
	start      time.Time
	maxEncoded int64
}

func (w *clipboardBitmapWriter) Write(data []byte) (int, error) {
	if w.budget.now().Sub(w.start) > w.budget.maxTime {
		return 0, errClipboardBitmapTime
	}
	if int64(len(data)) > w.maxEncoded-int64(w.Len()) {
		return 0, errClipboardBitmapMemory
	}
	return w.Buffer.Write(data)
}
