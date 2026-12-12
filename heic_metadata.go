package main

import (
	"bytes"
	"compress/zlib"
	"encoding/binary"
	"hash/crc32"
	"os"
)

const heicMaxMetadata = 16 << 20

type heicMetadata struct {
	sourceMetadata
	transformed bool // primary image has a non-identity irot or an imir
	sequence    bool
	alpha       bool // an alpha auxiliary image needs the reliable Go decoder
	protected   bool
}

type heicBox struct {
	typ  string
	data []byte
}

// HEIF metadata lives in ISO BMFF boxes, with Exif in an iloc item and ICC
// in a colr property associated with the primary image. Do not scan arbitrary
// byte signatures: that could pick a thumbnail's profile or compressed data.
func heicBoxes(data []byte) ([]heicBox, bool) {
	var boxes []heicBox
	for len(data) > 0 {
		if len(data) < 8 || len(boxes) >= 65536 {
			return nil, false
		}
		size, header := uint64(binary.BigEndian.Uint32(data[:4])), 8
		if size == 1 {
			if len(data) < 16 {
				return nil, false
			}
			size, header = binary.BigEndian.Uint64(data[8:16]), 16
		} else if size == 0 {
			size = uint64(len(data))
		}
		if size < uint64(header) || size > uint64(len(data)) {
			return nil, false
		}
		boxes = append(boxes, heicBox{string(data[4:8]), data[header:size]})
		data = data[size:]
	}
	return boxes, true
}

func readHEICMetadata(f *os.File) heicMetadata {
	var result heicMetadata
	info, err := f.Stat()
	if err != nil {
		return result
	}
	var meta []byte
	for pos := int64(0); pos < info.Size(); {
		var head [16]byte
		if _, err := f.ReadAt(head[:8], pos); err != nil {
			result.hadOther = true
			break
		}
		size, header := uint64(binary.BigEndian.Uint32(head[:4])), int64(8)
		if size == 1 {
			if _, err := f.ReadAt(head[8:], pos+8); err != nil {
				result.hadOther = true
				break
			}
			size, header = binary.BigEndian.Uint64(head[8:]), 16
		} else if size == 0 {
			size = uint64(info.Size() - pos)
		}
		if size < uint64(header) || size > uint64(info.Size()-pos) {
			result.hadOther = true
			break
		}
		switch string(head[4:8]) {
		case "moov":
			// Decode returns frame one for sequences. Reject them before
			// any still-image path can silently discard the other frames.
			result.sequence = true
		case "meta":
			length := int64(size) - header
			if length < 4 || length > heicMaxMetadata {
				result.hadOther = true
				break
			}
			meta = make([]byte, length)
			if _, err := f.ReadAt(meta, pos+header); err != nil {
				meta = nil
				result.hadOther = true
			}
		}
		pos += int64(size)
	}
	if len(meta) < 4 {
		return result
	}
	children, ok := heicBoxes(meta[4:]) // meta is a FullBox
	if !ok {
		result.hadOther = true
		return result
	}
	var primary uint64
	var properties, references []heicBox
	var exifIDs []uint64
	for _, box := range children {
		switch box.typ {
		case "pitm":
			if len(box.data) >= 6 {
				pos, width := 4, 2
				if box.data[0] != 0 {
					width = 4
				}
				primary, _ = heicUint(box.data, &pos, width)
			}
		case "iprp":
			var valid bool
			properties, valid = heicBoxes(box.data)
			result.hadOther = result.hadOther || !valid
		case "iref":
			if len(box.data) >= 4 {
				references = append(references, box)
			}
		case "iinf":
			if len(box.data) < 6 {
				result.hadOther = true
				continue
			}
			start := 6
			if box.data[0] != 0 {
				start = 8
			}
			if start > len(box.data) {
				continue
			}
			entries, valid := heicBoxes(box.data[start:])
			result.hadOther = result.hadOther || !valid
			for _, entry := range entries {
				if entry.typ != "infe" || len(entry.data) < 12 {
					continue
				}
				pos, width := 4, 2
				if entry.data[0] == 3 {
					width = 4
				} else if entry.data[0] != 2 {
					continue
				}
				id, valid := heicUint(entry.data, &pos, width)
				protection, protectionOK := heicUint(entry.data, &pos, 2)
				if !valid || !protectionOK || pos+4 > len(entry.data) {
					continue
				}
				result.protected = result.protected || protection != 0
				switch string(entry.data[pos : pos+4]) {
				case "Exif":
					exifIDs = append(exifIDs, id)
					result.hadEXIF = true
				case "mime":
					result.hadOther = true // XMP and other MIME metadata
				}
			}
		}
	}
	var ipco []heicBox
	for _, box := range properties {
		if box.typ == "ipco" {
			ipco, _ = heicBoxes(box.data)
		}
	}
	for _, property := range ipco {
		if property.typ != "auxC" || len(property.data) < 4 {
			continue
		}
		aux := property.data[4:] // auxC is a FullBox, then a zero-terminated URN
		if end := bytes.IndexByte(aux, 0); end >= 0 {
			switch string(aux[:end]) {
			case "urn:mpeg:hevc:2015:auxid:1", "urn:mpeg:mpegB:cicp:systems:auxiliary:alpha":
				result.alpha = true
			}
		}
	}
	for _, box := range properties {
		if box.typ != "ipma" {
			continue
		}
		for _, index := range heicPropertyIndices(box.data, primary) {
			if index < 1 || index > len(ipco) {
				result.hadOther = true
				continue
			}
			property := ipco[index-1]
			switch property.typ {
			case "irot":
				result.transformed = result.transformed || len(property.data) == 1 && property.data[0]&3 != 0
			case "imir":
				result.transformed = result.transformed || len(property.data) == 1
			case "colr":
				if len(property.data) >= 4 && (string(property.data[:4]) == "prof" || string(property.data[:4]) == "rICC") {
					result.hadICC = true
					result.heicICC = property.data[4:]
					result.iccSpace = iccColorSpace(result.heicICC)
				}
			}
		}
	}
	for _, id := range exifIDs {
		matches, linked := heicDescribesPrimary(references, id, primary)
		if !matches && (len(exifIDs) > 1 || linked) {
			continue
		}
		raw := heicItemData(f, children, id)
		if len(raw) >= 4 {
			start := uint64(4) + uint64(binary.BigEndian.Uint32(raw[:4]))
			if start < uint64(len(raw)) {
				result.exif = raw[start:]
			}
		}
		break
	}
	return result
}

func heicUint(data []byte, pos *int, width int) (uint64, bool) {
	if width < 0 || width > 8 || *pos < 0 || *pos > len(data)-width {
		return 0, false
	}
	var value uint64
	for range width {
		value = value<<8 | uint64(data[*pos])
		*pos += 1
	}
	return value, true
}

func heicPropertyIndices(data []byte, primary uint64) []int {
	if len(data) < 8 {
		return nil
	}
	pos := 4
	count, _ := heicUint(data, &pos, 4)
	idWidth, indexWidth := 2, 1
	if data[0] != 0 {
		idWidth = 4
	}
	if data[3]&1 != 0 {
		indexWidth = 2
	}
	for range count {
		id, ok := heicUint(data, &pos, idWidth)
		n, valid := heicUint(data, &pos, 1)
		if !ok || !valid {
			return nil
		}
		var indices []int
		for range n {
			index, ok := heicUint(data, &pos, indexWidth)
			if !ok {
				return nil
			}
			if id == primary {
				indices = append(indices, int(index&uint64(1<<(indexWidth*8-1)-1)))
			}
		}
		if id == primary {
			return indices
		}
	}
	return nil
}

func heicDescribesPrimary(references []heicBox, id, primary uint64) (matches, linked bool) {
	for _, reference := range references {
		width := 2
		if reference.data[0] != 0 {
			width = 4
		}
		boxes, _ := heicBoxes(reference.data[4:])
		for _, box := range boxes {
			if box.typ != "cdsc" {
				continue
			}
			pos := 0
			from, ok := heicUint(box.data, &pos, width)
			count, valid := heicUint(box.data, &pos, 2)
			if !ok || !valid || from != id {
				continue
			}
			linked = true
			for range count {
				to, ok := heicUint(box.data, &pos, width)
				if ok && to == primary {
					return true, true
				}
			}
		}
	}
	return false, linked
}

func heicItemData(f *os.File, children []heicBox, wanted uint64) []byte {
	var data, idat []byte
	for _, box := range children {
		switch box.typ {
		case "iloc":
			data = box.data
		case "idat":
			idat = box.data
		}
	}
	if len(data) < 8 || data[0] > 2 {
		return nil
	}
	version, pos := data[0], 6
	idWidth, countWidth := 2, 2
	if version == 2 {
		idWidth, countWidth = 4, 4
	}
	count, ok := heicUint(data, &pos, countWidth)
	if !ok {
		return nil
	}
	for range count {
		id, ok := heicUint(data, &pos, idWidth)
		var method uint64
		methodOK := true
		if version != 0 {
			method, methodOK = heicUint(data, &pos, 2)
			method &= 15
		}
		ref, refOK := heicUint(data, &pos, 2)
		base, baseOK := heicUint(data, &pos, int(data[5]>>4))
		extents, extOK := heicUint(data, &pos, 2)
		if !ok || !methodOK || !refOK || !baseOK || !extOK {
			return nil
		}
		var item []byte
		for range extents {
			if version != 0 {
				if _, ok := heicUint(data, &pos, int(data[5]&15)); !ok {
					return nil
				}
			}
			offset, offOK := heicUint(data, &pos, int(data[4]>>4))
			length, lenOK := heicUint(data, &pos, int(data[4]&15))
			if !offOK || !lenOK {
				return nil
			}
			if id != wanted {
				continue
			}
			if ref != 0 || method > 1 || length == 0 || length > uint64(heicMaxMetadata-len(item)) || offset > ^uint64(0)-base {
				return nil
			}
			offset += base
			part := make([]byte, int(length))
			if method == 1 {
				if offset > uint64(len(idat)) || length > uint64(len(idat))-offset {
					return nil
				}
				copy(part, idat[offset:offset+length])
			} else if offset > uint64(^uint64(0)>>1) {
				return nil
			} else if _, err := f.ReadAt(part, int64(offset)); err != nil {
				return nil
			}
			item = append(item, part...)
		}
		if id == wanted {
			return item
		}
	}
	return nil
}

func heicEXIFOrientation(exif []byte) int {
	if len(exif) < 8 {
		return 1
	}
	var order binary.ByteOrder
	switch string(exif[:2]) {
	case "II":
		order = binary.LittleEndian
	case "MM":
		order = binary.BigEndian
	default:
		return 1
	}
	if order.Uint16(exif[2:4]) != 42 {
		return 1
	}
	entries, _, ok := readTIFFIFD(exif, int(order.Uint32(exif[4:8])), order)
	if ok {
		for _, entry := range entries {
			if entry.tag == 0x0112 && entry.typ == 3 && entry.count == 1 {
				value := order.Uint16(exif[entry.offset+8 : entry.offset+10])
				if value >= 1 && value <= 8 {
					return int(value)
				}
			}
		}
	}
	return 1
}

// Wrap the existing opaque ICC bytes in the destination container. This
// changes their representation, never the profile or the pixel colour space.
func heicPNGICC(profile []byte) []byte {
	var compressed bytes.Buffer
	zw := zlib.NewWriter(&compressed)
	if _, err := zw.Write(profile); err != nil {
		return nil
	}
	if err := zw.Close(); err != nil {
		return nil
	}
	data := append([]byte("ICC\x00\x00"), compressed.Bytes()...)
	chunk := make([]byte, 12+len(data))
	binary.BigEndian.PutUint32(chunk[:4], uint32(len(data)))
	copy(chunk[4:8], "iCCP")
	copy(chunk[8:], data)
	binary.BigEndian.PutUint32(chunk[len(chunk)-4:], crc32.ChecksumIEEE(chunk[4:len(chunk)-4]))
	return chunk
}

func heicJPEGICC(profile []byte) [][]byte {
	const payloadSize = 65535 - 2 - 14 // JPEG length and ICC identifier/index
	count := (len(profile) + payloadSize - 1) / payloadSize
	if count == 0 || count > 255 {
		return nil
	}
	var segments [][]byte
	for i := 0; i < count; i++ {
		payload := profile[i*payloadSize : min((i+1)*payloadSize, len(profile))]
		segment := []byte{0xff, 0xe2, 0, 0}
		binary.BigEndian.PutUint16(segment[2:], uint16(16+len(payload)))
		segment = append(segment, "ICC_PROFILE\x00"...)
		segment = append(segment, byte(i+1), byte(count))
		segments = append(segments, append(segment, payload...))
	}
	return segments
}
