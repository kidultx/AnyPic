// check-heic-build verifies the linked HEIC backend of packaged executables.
// Inspect every Mach-O slice: go version -m alone only reports one architecture
// of a universal macOS binary. HEIC must use the h265 pure-Go decoder (#54),
// without the archived heic library or wazero JIT that crashed under hardened
// runtime (#51), and builds must remain free of cgo.
package main

import (
	"bytes"
	"debug/buildinfo"
	"debug/macho"
	"encoding/binary"
	"fmt"
	"io"
	"os"
	"runtime/debug"
	"strings"
)

func main() {
	if len(os.Args) < 2 {
		fmt.Fprintln(os.Stderr, "usage: check-heic-build <executable> [...]")
		os.Exit(2)
	}
	for _, path := range os.Args[1:] {
		if err := checkBinary(path); err != nil {
			fmt.Fprintf(os.Stderr, "%s: %v\n", path, err)
			os.Exit(1)
		}
	}
}

func checkBinary(path string) error {
	f, err := os.Open(path)
	if err != nil {
		return err
	}
	defer f.Close()
	var magic [4]byte
	if _, err := f.ReadAt(magic[:], 0); err != nil {
		return err
	}
	if binary.BigEndian.Uint32(magic[:]) == macho.MagicFat {
		fat, err := macho.NewFatFile(f)
		if err != nil {
			return err
		}
		for _, arch := range fat.Arches {
			r := io.NewSectionReader(f, int64(arch.Offset), int64(arch.Size))
			if err := checkImage(path, r); err != nil {
				return fmt.Errorf("%s: %w", arch.Cpu, err)
			}
		}
		return nil
	}
	return checkImage(path, f)
}

func checkImage(path string, r io.ReaderAt) error {
	info, err := buildinfo.Read(r)
	if err != nil {
		return err
	}
	if err := checkBuildInfo(info); err != nil {
		return err
	}
	linked, err := containsHEICPackage(r)
	if err != nil {
		return err
	}
	if !linked {
		return fmt.Errorf("github.com/gen2brain/h265/heic package is not linked")
	}
	settings := map[string]string{}
	for _, setting := range info.Settings {
		settings[setting.Key] = setting.Value
	}
	fmt.Printf("%s: %s/%s CGO_ENABLED=0; h265/heic linked, archived heic and wazero absent\n", path, settings["GOOS"], settings["GOARCH"])
	return nil
}

func checkBuildInfo(info *debug.BuildInfo) error {
	cgo := ""
	for _, setting := range info.Settings {
		if setting.Key == "CGO_ENABLED" {
			cgo = setting.Value
		}
	}
	if cgo != "0" {
		return fmt.Errorf("CGO_ENABLED must be 0 (got %q)", cgo)
	}
	h265Linked := false
	for _, dep := range info.Deps {
		if dep.Path == "github.com/gen2brain/h265" {
			h265Linked = true
		}
		if dep.Path == "github.com/gen2brain/heic" {
			return fmt.Errorf("archived github.com/gen2brain/heic is linked")
		}
		if dep.Path == "github.com/tetratelabs/wazero" || strings.HasPrefix(dep.Path, "github.com/tetratelabs/wazero/") {
			return fmt.Errorf("wazero is linked; HEIC must not use JIT executable pages")
		}
	}
	if !h265Linked {
		return fmt.Errorf("h265 dependency missing; expected an AnyPic executable")
	}
	return nil
}

// Build info lists modules, not packages. Go retains package-qualified symbol
// names even in MyGo's stripped executables, so require the HEIC package too,
// not merely the lower-level HEVC decoder from the same module.
func containsHEICPackage(r io.ReaderAt) (bool, error) {
	prefix := []byte("github.com/gen2brain/h265/heic.")
	buf := make([]byte, 64<<10)
	var offset int64
	carry := 0
	for {
		n, err := r.ReadAt(buf[carry:], offset)
		if bytes.Contains(buf[:carry+n], prefix) {
			return true, nil
		}
		if err == io.EOF {
			return false, nil
		}
		if err != nil {
			return false, err
		}
		offset += int64(n)
		end := carry + n
		carry = min(len(prefix)-1, end)
		copy(buf, buf[end-carry:end])
	}
}
