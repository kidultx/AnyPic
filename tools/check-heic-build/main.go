// check-heic-build verifies the linked HEIC backend of packaged executables.
// Inspect every Mach-O slice: go version -m alone only reports one architecture
// of a universal macOS binary. Build tags must not silently regress to wazero,
// whose JIT pages are killed by macOS hardened runtime (#51).
package main

import (
	"debug/buildinfo"
	"debug/macho"
	"encoding/binary"
	"fmt"
	"io"
	"os"
	"runtime/debug"
	"slices"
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
	settings := map[string]string{}
	for _, setting := range info.Settings {
		settings[setting.Key] = setting.Value
	}
	fmt.Printf("%s: %s/%s tags=%s; HEIC linked, wazero absent\n", path, settings["GOOS"], settings["GOARCH"], settings["-tags"])
	return nil
}

func checkBuildInfo(info *debug.BuildInfo) error {
	var tags []string
	for _, setting := range info.Settings {
		if setting.Key == "-tags" {
			tags = strings.Fields(strings.ReplaceAll(setting.Value, ",", " "))
		}
	}
	if !slices.Contains(tags, "wasm2go") {
		return fmt.Errorf("missing wasm2go build tag (got %v)", tags)
	}
	heicLinked := false
	for _, dep := range info.Deps {
		if dep.Path == "github.com/gen2brain/heic" {
			heicLinked = true
		}
		if dep.Path == "github.com/tetratelabs/wazero" || strings.HasPrefix(dep.Path, "github.com/tetratelabs/wazero/") {
			return fmt.Errorf("wazero is linked; HEIC must not use JIT executable pages")
		}
	}
	if !heicLinked {
		return fmt.Errorf("HEIC dependency missing; expected an AnyPic executable")
	}
	return nil
}
