package main

import (
	"crypto/rand"
	"errors"
	"strings"
)

// Preset names a compression recipe, excluding output location and all app
// preferences. An empty built-in name is resolved through the catalogs by ID;
// a user-supplied name (including a renamed built-in) is displayed verbatim.
type Preset struct {
	ID           string `json:"id"`
	Name         string `json:"name"`
	Format       string `json:"format"`
	Quality      int    `json:"quality"`
	MaxDimension int    `json:"maxDimension"`
	TargetBytes  int64  `json:"targetBytes"`
	Suffix       string `json:"suffix"`
}

const (
	presetDocument = "builtin-document"
	presetSocial   = "builtin-social"
	presetLossless = "builtin-lossless"
)

func defaultPresets() []Preset {
	return []Preset{
		{ID: presetDocument, Format: "webp", Quality: 82, MaxDimension: 1600, TargetBytes: 500 * 1024, Suffix: "-anypic"},
		{ID: presetSocial, Format: "jpeg", Quality: 85, MaxDimension: 1920, Suffix: "-anypic"},
		{ID: presetLossless, Format: "png", Quality: 82, Suffix: "-anypic"},
	}
}

func isBuiltinPreset(id string) bool {
	return id == presetDocument || id == presetSocial || id == presetLossless
}

// compressionParameters is a value snapshot: presets cannot mutate a queued
// image or the parameters owned by an already running batch (#52).
type compressionParameters struct {
	format       string
	quality      int
	maxDimension int
	targetBytes  int64
	suffix       string
}

func parametersOf(s Settings) compressionParameters {
	return compressionParameters{s.Format, s.Quality, s.MaxDimension, s.TargetSize, s.Suffix}
}

func (p compressionParameters) apply(s Settings) Settings {
	s.Format, s.Quality, s.MaxDimension, s.TargetSize, s.Suffix = p.format, p.quality, p.maxDimension, p.targetBytes, p.suffix
	return s
}

func (p compressionParameters) normalized() compressionParameters {
	switch p.format {
	case "auto", "jpeg", "png", "webp":
	default:
		p.format = "auto"
	}
	if p.quality < 1 {
		p.quality = 82
	}
	if p.quality > 100 {
		p.quality = 100
	}
	if p.maxDimension < 0 {
		p.maxDimension = 0
	}
	if p.maxDimension > 0 && p.maxDimension < 320 {
		p.maxDimension = 320
	}
	p.suffix = strings.TrimSpace(p.suffix)
	p.suffix = strings.Map(func(r rune) rune {
		if r == '/' || r == '\\' || r == ':' || r == 0 {
			return -1
		}
		return r
	}, p.suffix)
	if p.suffix == "" {
		p.suffix = "-anypic"
	}
	if len([]rune(p.suffix)) > 32 {
		p.suffix = string([]rune(p.suffix)[:32])
	}
	// Preserve the existing target-size bounds: zero is quality mode, and a
	// positive cap smaller than 1 KB is lifted to 1 KB.
	if p.targetBytes < 0 {
		p.targetBytes = 0
	}
	if p.targetBytes > 0 && p.targetBytes < 1024 {
		p.targetBytes = 1024
	}
	if p.targetBytes > maxFileSize {
		p.targetBytes = maxFileSize
	}
	return p
}

func (p Preset) parameters() compressionParameters {
	return compressionParameters{p.Format, p.Quality, p.MaxDimension, p.TargetBytes, p.Suffix}
}

func normalizePreset(p Preset) Preset {
	n := p.parameters().normalized()
	p.Format, p.Quality, p.MaxDimension, p.TargetBytes, p.Suffix = n.format, n.quality, n.maxDimension, n.targetBytes, n.suffix
	p.ID, p.Name = strings.TrimSpace(p.ID), strings.TrimSpace(p.Name)
	return p
}

func cloneSettings(s Settings) Settings {
	if s.Presets != nil {
		s.Presets = append([]Preset{}, s.Presets...)
	}
	return s
}

func normalizePresetSettings(s Settings) Settings {
	// Missing/null means an old file; [] is an intentional deletion of every
	// preset. Never refill an existing list or resurrect deleted built-ins.
	if s.Presets == nil {
		s.Presets = defaultPresets()
	} else {
		presets := make([]Preset, 0, len(s.Presets))
		seen := make(map[string]bool, len(s.Presets))
		for _, p := range s.Presets {
			p = normalizePreset(p)
			if p.ID == "" || seen[p.ID] || (p.Name == "" && !isBuiltinPreset(p.ID)) {
				continue
			}
			seen[p.ID] = true
			presets = append(presets, p)
		}
		s.Presets = presets
	}
	if s.ActivePreset != "" {
		for _, p := range s.Presets {
			if p.ID == s.ActivePreset {
				return p.parameters().apply(s)
			}
		}
		s.ActivePreset = ""
	}
	return s
}

// SelectPreset changes the parameters for future additions only. The empty ID
// leaves the current parameters in manual mode; neither path touches the queue.
func (a *AnyPic) SelectPreset(id string) (Settings, error) {
	a.mu.Lock()
	s := cloneSettings(a.settings)
	if id != "" {
		found := false
		for _, p := range s.Presets {
			if p.ID == id {
				s = p.parameters().apply(s)
				found = true
				break
			}
		}
		if !found {
			a.mu.Unlock()
			return s, errors.New(tr().GoErrUnknownPreset())
		}
	}
	s.ActivePreset = id
	a.settings = cloneSettings(s)
	a.mu.Unlock()
	return s, a.persistSettings()
}

// SavePreset creates (empty ID) or edits a recipe. Creating selects the new
// recipe; editing reapplies it only when it is already selected.
func (a *AnyPic) SavePreset(p Preset) (Settings, error) {
	p = normalizePreset(p)
	a.mu.Lock()
	s := cloneSettings(a.settings)
	creating := p.ID == ""
	if p.Name == "" && (creating || !isBuiltinPreset(p.ID)) {
		a.mu.Unlock()
		return s, errors.New(tr().GoErrPresetNameRequired())
	}
	if creating {
		p.ID = "user-" + rand.Text()
		s.Presets = append(s.Presets, p)
		s.ActivePreset = p.ID
	} else {
		found := false
		for i := range s.Presets {
			if s.Presets[i].ID == p.ID {
				s.Presets[i] = p
				found = true
				break
			}
		}
		if !found {
			a.mu.Unlock()
			return s, errors.New(tr().GoErrUnknownPreset())
		}
	}
	s = normalizePresetSettings(s)
	a.settings = cloneSettings(s)
	a.mu.Unlock()
	return s, a.persistSettings()
}

// DeletePreset keeps the last parameters when the active recipe is deleted.
func (a *AnyPic) DeletePreset(id string) (Settings, error) {
	a.mu.Lock()
	s := cloneSettings(a.settings)
	found := false
	for i, p := range s.Presets {
		if p.ID == id {
			s.Presets = append(s.Presets[:i], s.Presets[i+1:]...)
			found = true
			break
		}
	}
	if !found {
		a.mu.Unlock()
		return s, errors.New(tr().GoErrUnknownPreset())
	}
	if s.ActivePreset == id {
		s.ActivePreset = ""
	}
	a.settings = cloneSettings(s)
	a.mu.Unlock()
	return s, a.persistSettings()
}
