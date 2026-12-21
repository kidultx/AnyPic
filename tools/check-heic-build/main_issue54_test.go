package main

import (
	"bytes"
	"runtime/debug"
	"strings"
	"testing"
)

func TestIssue54PureGoHEICBuildDependencies(t *testing.T) {
	for _, tc := range []struct {
		name, cgo string
		modules   []string
		wantError string
	}{
		{"h265-without-tags", "0", []string{"github.com/gen2brain/h265"}, ""},
		{"archived-decoder", "0", []string{"github.com/gen2brain/h265", "github.com/gen2brain/heic"}, "gen2brain/heic"},
		{"wazero", "0", []string{"github.com/gen2brain/h265", "github.com/tetratelabs/wazero"}, "wazero"},
		{"wrong-executable", "0", nil, "h265"},
		{"cgo-enabled", "1", []string{"github.com/gen2brain/h265"}, "CGO_ENABLED"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			info := &debug.BuildInfo{Settings: []debug.BuildSetting{{Key: "CGO_ENABLED", Value: tc.cgo}}}
			for _, module := range tc.modules {
				info.Deps = append(info.Deps, &debug.Module{Path: module})
			}
			err := checkBuildInfo(info)
			if tc.wantError == "" {
				if err != nil {
					t.Fatalf("pure Go h265 must build without special tags: %v", err)
				}
			} else if err == nil || !strings.Contains(err.Error(), tc.wantError) {
				t.Fatalf("check = %v; want error naming %q", err, tc.wantError)
			}
		})
	}
}

func TestIssue54HEICPackageAcrossReadBoundary(t *testing.T) {
	for _, tc := range []struct {
		name, symbol string
		want         bool
	}{
		{"heic", "github.com/gen2brain/h265/heic.Decode", true},
		{"hevc-only", "github.com/gen2brain/h265/hevc.Decode", false},
	} {
		t.Run(tc.name, func(t *testing.T) {
			data := append(make([]byte, (64<<10)-11), tc.symbol...)
			data = append(data, make([]byte, 100)...)
			got, err := containsHEICPackage(bytes.NewReader(data))
			if err != nil || got != tc.want {
				t.Fatalf("HEIC package = %v, %v; want %v", got, err, tc.want)
			}
		})
	}
}
