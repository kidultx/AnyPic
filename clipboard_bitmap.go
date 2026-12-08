package main

import (
	"bytes"
	"errors"
	"image"
	"image/color"
	"image/draw"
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

// Bound PNG preparation and retained encoded buffers, not the receiving
// application's memory. macOS/Linux PNG reuse holds only byte buffers; on
// Windows the delayed CF_DIB provider decodes the PNG and allocates the DIB in
// AnyPic's own process, so reuse is still priced against the native pixel
// budget. Transcodes estimate decoding/encoding and native publication
// separately: publication does not retain the source decode. Never encode in a
// UI provider.
func prepareClipboardBitmap(data []byte, budget clipboardBitmapBudget) (bitmap []byte, omitted string) {
	start := budget.now()
	config, _, err := image.DecodeConfig(bytes.NewReader(data))
	if err != nil {
		// The standard TIFF decoder rejects some layouts that our existing
		// JPEG-strip fallback accepts. Read only its metadata here, so its
		// canvas is still subject to the budget before any full decode.
		config, err = decodeJPEGTIFFConfig(bytes.NewReader(data))
	}
	if budget.now().Sub(start) > budget.maxTime {
		return nil, "time"
	}
	if err != nil || config.Width <= 0 || config.Height <= 0 {
		return nil, "unavailable"
	}
	isPNG := bytes.HasPrefix(data, pngSignature)
	maxEncoded := clipboardBitmapEncodedLimit(config, data, isPNG, budget.maxBytes)
	if maxEncoded <= 0 {
		return nil, "memory"
	}
	if isPNG {
		if clipboardPlatform == "windows" {
			// Windows publishes the PNG through a delayed CF_DIB provider, so
			// a receiver's paste decodes this PNG inside AnyPic's process. A
			// tiny PNG can describe a gigapixel canvas; price the later native
			// work here instead of trusting the encoded size alone.
			maxEncoded = min(maxEncoded, clipboardBitmapNativeEncodedLimit(config, int64(len(data)), budget.maxBytes))
			if maxEncoded <= 0 {
				return nil, "memory"
			}
		}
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
	img = clipboardBitmapEightBitImage(img)
	if budget.now().Sub(start) > budget.maxTime {
		return nil, "time"
	}
	// Use the actual oriented/normalized output model so Windows' later PNG
	// decode and DIB work is priced at eight bits per pixel instead of RGB16.
	bounds := img.Bounds()
	maxEncoded = min(maxEncoded, clipboardBitmapNativeEncodedLimit(image.Config{
		ColorModel: img.ColorModel(), Width: bounds.Dx(), Height: bounds.Dy(),
	}, int64(len(data)), budget.maxBytes))
	if maxEncoded <= 0 {
		return nil, "memory"
	}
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

// clipboardBitmapEightBitImage converts an unrotated JPEG's *image.YCbCr to
// eight-bit RGBA before PNG encoding. image/png has no YCbCr fast path, so it
// falls back to cbTC16 and reads every pixel through At().RGBA(): twice the
// encoded bytes and much more work for no extra precision. JPEG samples are
// already eight-bit, and this is the same color.YCbCrToRGB conversion
// image.YCbCr.At applies, so the RGBA pixels are the JPEG's eight-bit RGB
// values; the 16-bit path carried extra transform precision, not source
// precision. Nothing is resampled, quantized or budget-fitted; 16-bit sources
// and every other color model keep their representation.
func clipboardBitmapEightBitImage(img image.Image) image.Image {
	ycc, ok := img.(*image.YCbCr)
	if !ok {
		return img
	}
	b := ycc.Bounds()
	out := image.NewRGBA(image.Rect(0, 0, b.Dx(), b.Dy()))
	draw.Draw(out, out.Bounds(), ycc, b.Min, draw.Src)
	return out
}

func clipboardBitmapEncodedLimit(config image.Config, data []byte, isPNG bool, limit int64) int64 {
	if limit <= 0 || config.Width <= 0 || config.Height <= 0 {
		return 0
	}
	if isPNG {
		// Original bytes are also the PNG output: source + immutable transfer
		// snapshot + native payload. No decoder, clone or filter rows exist.
		return limit / 3
	}
	decodedBytes := int64(4)
	switch config.ColorModel.Convert(color.NRGBA64{}).(type) {
	case color.RGBA64, color.NRGBA64, color.Gray16, color.Alpha16:
		decodedBytes = 8
	}
	// Count the source once, two output-buffer capacities during encoding,
	// and three encoded buffers during publication (output, snapshot, native).
	// Taking the smaller phase limit avoids summing a finished source decode
	// with Windows' later PNG decode / DIB / native DIB copy.
	remaining := limit - int64(len(data))
	width, height := int64(config.Width), int64(config.Height)
	rowWidth := max(width, height) // EXIF may rotate before PNG encoding.
	// BestSpeed's flate state plus all six filter/previous rows. Divide before
	// multiplying so extreme or corrupt dimensions cannot overflow.
	const encoderWorkBytes = 1 << 20
	const rowBytesPerPixel = 8 // Covers 16-bit output rows as well.
	if remaining <= encoderWorkBytes+6 || rowWidth > (remaining-encoderWorkBytes-6)/(6*rowBytesPerPixel) {
		return 0
	}
	encoding := remaining - encoderWorkBytes - 6*rowBytesPerPixel*rowWidth - 6
	encoding = clipboardBitmapAfterPixels(encoding, config, decodedBytes+4) // Decode + possible EXIF clone.
	// Native pixel work is checked after decoding, using the actual PNG
	// output model. This predecode check still bounds every source canvas.
	return min(encoding/2, remaining/3)
}

func clipboardBitmapNativeEncodedLimit(config image.Config, sourceBytes, limit int64) int64 {
	if sourceBytes < 0 || limit <= sourceBytes || config.Width <= 0 || config.Height <= 0 {
		return 0
	}
	remaining := limit - sourceBytes
	if clipboardPlatform == "windows" {
		pngPixelBytes := int64(8)
		if _, paletted := config.ColorModel.(color.Palette); paletted {
			pngPixelBytes = 4
		} else {
			switch config.ColorModel {
			case color.GrayModel, color.RGBAModel, color.NRGBAModel, color.AlphaModel:
				pngPixelBytes = 4
			}
		}
		// MyGo's provider returns only Go DIB bytes; its decoded PNG is not
		// retained when those bytes are copied to native memory. The two
		// stages therefore cost max(PNG decode + DIB, DIB + native copy),
		// i.e. 8 B/px for eight-bit PNG and 12 B/px for 16-bit PNG. JPEG is
		// converted to eight-bit RGBA before encoding, so it pays 8 B/px.
		// macOS/Linux publish PNG bytes directly and must not pay for
		// Windows' DIB work.
		const dibHeaderBytes = 40
		remaining = clipboardBitmapAfterPixels(remaining-2*dibHeaderBytes, config, max(pngPixelBytes+4, 8))
	}
	return remaining / 3
}

func clipboardBitmapAfterPixels(available int64, config image.Config, bytesPerPixel int64) int64 {
	width, height := int64(config.Width), int64(config.Height)
	if available <= 0 || width <= 0 || height <= 0 || width > available/bytesPerPixel/height {
		return 0
	}
	return available - width*height*bytesPerPixel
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
