# AnyPic · Lighter, still stunning

[中文](README.md) · English

AnyPic is a cross-platform image-compression desktop app built with [MyGo](https://github.com/egoist/mygo). Its interface is modeled on clean desktop tools: white cards with hairline borders on a neutral canvas, gray pill-shaped controls, segmented switches with white thumbs, hairline dividers, and a sparing indigo accent. Settings live in the sidebar, and actions sit next to the content. Every image is processed locally.

The interface follows the system language (English when Chinese is not available) and ships in Simplified Chinese and English; Preferences → Appearance → Language pins either one.

Website and 40-second intro video: <https://kidultx.github.io/AnyPic/>

![AnyPic interface](docs/screenshot.png)

## Download

| Platform | Installer |
| --- | --- |
| macOS (universal: Intel / Apple Silicon) | `AnyPic <version>.dmg` |
| Windows 10/11 | `AnyPic Setup <version> amd64.exe` |
| Linux | `anypic_<version>_amd64.deb` or `anypic-<version>-linux-amd64.tar.gz` |

Download the installer for your platform from the [Releases](../../releases) page. Installers are built automatically by GitHub Actions whenever a release tag is pushed (see “Release & CI” below). After installation, About AnyPic → Check for Updates (「关于 AnyPic → 检查更新」) lets you check for a new version from inside the app and download and install it: on Windows and macOS AnyPic asks you to quit before it opens the installer, and on Linux it reveals the downloaded file.

> macOS: the installer is not notarized by Apple. If Gatekeeper blocks the first launch, go to System Settings → Privacy & Security and click “Open Anyway”. Linux requires system WebKitGTK (`libwebkit2gtk-4.1`) to run; Windows requires WebView2 (usually preinstalled on Windows 10/11).

## Features

- **Batch processing**: drag in files or whole folders, or use the system picker to add up to 500 images at once. Images beyond the per-add cap are reported as one aggregate count instead of being silently truncated; in a folder, formats that are recognisably images but not supported yet (AVIF, PSD, RAW, …) are reported as skipped, while ordinary files such as `.DS_Store`, videos and text stay quiet.
- **Open With**: AnyPic registers as an image handler — choose AnyPic from Open With in Finder / Explorer, drag an image onto the Dock / taskbar icon, or pass a path on the command line, and it goes straight into the queue (on Windows / Linux, later launches hand the file to the already-running instance).
- **Queue batch actions**: select several images or all of them and remove the selection in one click (undoable), and filter the queue by filename. The queue also behaves like a real list: ↑/↓ move, Shift+↑/↓ or Shift+click select a range, ⌘/Ctrl+A selects the visible rows, ⌘/Ctrl+C copies the focused row's compressed result, Delete/Backspace removes the selection (⌘⌫ still clears the queue), and Space or Enter opens the preview. Right-click any row for preview, copy image, beautify, export, Show in Folder, or remove — the same in list and grid view.
- **Copy a compressed result**: the row's Copy Image button, context menu, preview window, or ⌘C / Ctrl+C on a focused row offers both a compressed-file reference and a PNG bitmap on macOS / Windows, letting the receiving application choose. File references preserve the JPEG / WebP / PNG bytes, size and all animation frames; the PNG alternative supports image pasting into browsers and editors. The toast reports each representation's actual size. Linux uses PNG only to preserve compatibility with web paste handlers that accept only PNG; a failed file-reference write also falls back to PNG. Every bitmap path copies just the first animation frame and says so. If PNG preparation actually exceeds 200ms or the platform's estimated buffers exceed 50MiB, only the file reference is offered. The toast identifies the time or memory reason and warns that the bitmap is omitted and some applications may not paste an image. On macOS / Linux, reusing an existing PNG budgets only byte buffers, so Retina/4K dimensions alone do not trigger a downgrade; on Windows the delayed CF_DIB provider decodes the PNG in-process, so oversized canvases are still checked against the pixel budget. See the [clipboard contract](docs/subsystems/clipboard.md) for budget boundaries, platform test results, receiver preferences and temporary-file retention.
- **Paste to queue**: copy an image in another app and press ⌘V / Ctrl+V to add it to the queue; pasted images are saved to `Pictures/AnyPic`, alongside screenshots.
- **Hotkey screenshots**: the default is ⌘⌥S (Ctrl+Alt+S on Windows / Linux); click the shortcut in Preferences (⌘, or the sidebar's footer) to record a new combination. Capture a region of the screen at any time — the screenshot is saved to `Pictures/AnyPic` and added to the queue, and you can choose whether to copy it to the clipboard as well. On macOS the image is taken through a temporary file rather than the clipboard, so the paste-permission prompt does not keep coming back. On Windows the region selection is AnyPic's own overlay: one always-on-top window per monitor showing a frozen GDI capture taken the moment the hotkey fires, entirely locally; Esc, right-click, a plain click, losing the foreground, or 60 seconds of inactivity cancels, and the foreground goes back to the window that had it before the hotkey (except after a focus loss). “Compress captures and copy the result” (「截图后自动压缩并复制」) in Preferences → Screenshots is off by default; when enabled, the raw shot goes to the clipboard first, and the compressed result replaces it when compression finishes, so a paste in between still gets the shot. Replacement happens only while the clipboard still holds the image AnyPic put there — text, another image, or an emptied clipboard copied meanwhile is left alone. The switch depends on “Copy captures to the clipboard” and disables with it. The tray menu also offers “Copy the last compressed result again”.
- **Beautify in preview**: the preview has two tabs, Compare / Beautify (「对比 / 美化」). The beautify workspace offers six groups of controls — background (solid colors, gradient presets, 15 code-drawn day-card patterns, a custom color picker, and four embedded photos with adjustable blur and dim), corner radius, hairline border, shadow, padding, and canvas ratio (1:1 / 4:3 / 16:9, which only extends the canvas and never crops). Adjustments are reflected in the large preview in real time; when you are happy with them, apply in one click — this creates the file `<name>-美化.png` next to the original without touching it, then compresses and exports as usual. The Redact tool draws multiple mosaic rectangles, deletes them individually, and supports undo/redo. Redaction changes the source pixels before decoration; after Apply, exported and copied files contain those pixels. See the [redaction contract](docs/subsystems/redaction.md). Beautifying happens entirely on your machine; the pattern backdrops are drawn in code, the photo backdrops ship embedded in the app, and nothing is fetched over the network.
- **Lives in the tray**: after you close the window, AnyPic stays in the menu bar / notification area and the screenshot hotkey keeps working; Preferences lets you choose whether to hide the Dock icon while the window is closed (hidden by default). The menu bar icon can reopen the window or quit. Only one AnyPic runs at a time: starting it again while it is already running brings the existing window back to the front instead of opening a second copy.
- **Launch at login**: Preferences has a Launch AnyPic at login (「开机时启动 AnyPic」) toggle that writes to the system's login items (Login Items on macOS / XDG autostart on Linux / the Run registry key on Windows); the toggle stays in sync with the actual system state.
- **Smart compression**: JPG/PNG/WebP keep their format; GIF/BMP/TIFF and HEIC/HEIF become JPG when opaque or PNG when transparent. Default iPhone HEIC photos can go straight into the queue: decoding and portrait orientation correction happen locally, with no decoder installation required. Target size, resizing, beautify and redaction use the same pipeline, and explicit WebP output is available too. HEIC/HEIF are input formats only; transparency is never silently flattened onto black or white. See the [HEIC notes](docs/subsystems/heic.md) for decoding paths, batch performance and variant limits.
- **Animated images to WebP**: animated GIF / WebP become animated WebP with frame count, timing, looping and transparency preserved — never just the first frame; if transcoding makes the file bigger, the original is kept and labeled “Not smaller” (「未压小」) — the app only knows this run did not beat it, not that it was already optimal. APNG (animated PNG) is kept as the original and labelled “APNG kept” — never flattened to its first frame either; animation detection reads the file content, not the extension, so a renamed animation cannot slip through. Beautify (borders, backgrounds, etc.) does not support animated images yet.
- **Output formats**: Auto (「自动」), or JPG / PNG / WebP, with a quality slider covering 30–100; when JPG is selected, images with transparency are saved as PNG instead of being flattened onto a background.
- **Resize on demand**: limit the long edge to 3840, 2560, 1920, 1600, 1280 or 800 pixels, using Lanczos resampling; presets can also specify other edge limits of at least 320 pixels.
- **Target size**: cap each image at 500 KB / 1 MB / 2 MB or a custom limit. JPG/WebP and animations (converted to animated WebP) search for the highest quality that fits; when even the lowest quality is too large, the row says “Over target · min 58 KB · quality 10”, naming both the bytes it reached and the quality it used, and keeps the smallest result instead of quietly giving up. PNG is lossless and cannot tune quality to a cap, so the selector warns about it; the result may still exceed the cap. Transparent images also stay lossless PNG in target mode and may exceed it.
- **Scene presets and remembered parameters**: switch between “For documents”, “For social media” and “Original, lossless” from the toolbar. Edit, delete, or save the current format, quality, dimensions, target size and filename suffix as a new preset. Relaunching restores the last manual parameters or the selected preset. Switching presets affects images added next; queued images and running tasks keep their parameters. Output location, theme, language and screenshot preferences stay independent. See the [preset contract](docs/subsystems/presets.md).
- **Watched folder**: choose a folder under Preferences → Watched folder and enable it to compress and save new or changed images with their arrival-time parameters, even while AnyPic sits in the tray. Optional recursion is limited to 8 levels, and an independent output directory can override Save to. Polls run every 1.5 seconds; existing files form a startup baseline. Child symlinks and AnyPic's own outputs are skipped, filename collisions receive a sequence number, and originals are never overwritten. The 500-item queue reports files waiting for capacity and retries after items are removed. Directory errors turn watching off with a visible reason. See the [watch contract and limits](docs/subsystems/watch-folder.md).
- **Honest processing that never sacrifices clarity**: if re-encoding would not make the file smaller, the original is used as-is and labeled “Not smaller” — that describes this run, not a claim that the original was already optimal; when the original already fits a target size the row says “Within target”. Lossless PNG output is verified pixel by pixel, and any changed pixel sends the result back to the original with an explanation. Each row also shows a measured SSIM tier — “Nearly identical / Slight loss / Visible loss” — with the exact score on hover, so the label reflects the result's actual quality rather than the quality setting. Animations are not measured and say “Quality not measured” rather than passing off an unmeasured zero as a score. PNGs above 16 megapixels whose content does not compress cheaply use a fast encoding path to keep the run short; the row labels it “Large image fast mode” and says the result may not be the smallest possible, while compressible large images (UI screenshots, flat or gradient backgrounds) still get the full search.
- **Colour and metadata**: re-encodes keep compatible ICC profiles. PNG iCCP and JPEG APP2 segments are copied verbatim; a HEIC/HEIF primary image's raw ICC bytes are wrapped in JPG or PNG without an additional colour conversion, so P3 images keep their profile. A profile is carried only when its declared colour space matches the output pixels: contradictory combinations (a CMYK profile on 3-channel output, an RGB profile on a grayscale image) are dropped and the row says “Incompatible … ICC removed” — a wrong profile is never written into the file. CMYK sources have no colour-managed conversion in this build, so the original is kept and labelled; its colours are not guessed at. WebP output does not write ICC yet and says “ICC not written (WebP)” instead of losing it silently. JPG output selectively keeps JPEG and HEIC/HEIF EXIF: GPS is removed, camera model and timestamps stay, and Orientation is rewritten to 1 after rotating or flipping the pixels. HEIF container transforms take precedence to avoid rotating twice. HEIC-to-PNG/WebP drops EXIF and reports it, including GPS removal when GPS was present. Rows say “ICC · GPS removed”; incomplete, unparseable or unrepresentable metadata is reported as dropped.
- **Retry failures**: failed images can be retried in one click; completed images are not re-encoded.
- **Before / after**: drag a divider in the app to inspect the difference in detail before and after compression. Scroll or pinch to zoom and drag to pan (the two images move together), switch between “Fit” and “100%” with the current ratio shown, and use ←/→ to step through the queue.
- **Flexible saving**: save next to the original or to a folder you choose, with a custom filename suffix and batch export.
- **Chinese and English**: the interface follows the system language (English when Chinese is not available) and can be pinned to either under Preferences → Appearance → Language; the sidebar, menus, dialogs, error messages and aria labels switch together. The copy lives in on-device catalogs under `locales/`, so a new language needs no UI code changes.
- **A clean desktop interface**: a neutral background, white cards with hairline borders and clear tables, with a hideable title bar, native menus, keyboard shortcuts, drag and drop, light / dark themes, and window-state memory.
- **Privacy first**: no image uploads, no accounts, no telemetry; image processing happens entirely on your machine. If you add a folder from an SMB/NFS network mount, reading those files travels over the network — that is the input location you chose, not an upload by the app. The app's only network activity is checking for updates and downloading installers (only when you act, and only from GitHub Releases). Temporary files are cleaned up when the app quits; if compressed results are still unsaved, AnyPic asks first and offers Export First, Quit Anyway, or stay.

## Tech stack

| Layer | Implementation |
| --- | --- |
| Desktop framework | MyGo 0.6.4 (Go + system WebView, typed IPC) |
| Frontend | Vanilla TypeScript + Vite, no UI framework |
| Decoding / resizing | `disintegration/imaging`, Go standard library |
| JPEG / PNG | Go standard library; PNG also uses a custom filter search |
| WebP | `gen2brain/webp` (pure Go, embeds libwebp) |
| BMP / TIFF | `golang.org/x/image` |
| HEIC / HEIF | `gen2brain/heic` (libheif via purego / pure Go transpiled with wasm2go); `gen2brain/h265` (pure Go) for auxiliary alpha |

MyGo handles the window, menus, file dialogs, file drag and drop, and the Go ↔ TypeScript event bridge; the `AnyPic` service in `compressor.go` owns the queue, compression, thumbnails, previews and export.

## Development

Requires **Go 1.27.3+** and **Bun**:

```bash
bun install
bun run dev          # start the MyGo desktop dev environment
```

To preview just the frontend (opens in a browser in demo mode with sample data):

```bash
bun run dev:web
```

## Verification & packaging

```bash
bun run typecheck    # TypeScript type check
bun run test         # Outcome value-semantics and presentation tests
GOFLAGS=-tags=wasm2go go vet ./...
GOFLAGS=-tags=wasm2go go test -race -count=1 -timeout 25m ./...  # backend unit and integration tests (including the compression benchmark)
bun run build        # build the app bundle and installers under build/
```

`bun run dev` / `bun run build` and all three CI platforms set
`GOFLAGS=-tags=wasm2go`. The embedded HEIC backend compiles to Go, avoiding
wazero's JIT executable pages that macOS hardened runtime kills. The existing
signing policy and entitlements stay in place. See the [HEIC notes](docs/subsystems/heic.md)
for flag propagation, signed regression tests and measured performance.

The compressor ships with a fixed benchmark set (`testdata/benchmark/`, 19 cases, `du` 832 KB: two screenshots including a real app capture, three photos including two public-domain NASA JPL Earth photos, two transparent PNGs including the project logo, and two animations including one derived from the real screenshot). `TestBenchmarkSet` records each output format's size, SSIM, and the not-measured flag for animations, and compares them with `baseline.json`, catching a size regression above 2% or an SSIM loss above 0.002. The three quality tiers (0.98 / 0.92) are calibrated against this set at quality 82: real screenshots and the logo score 0.999–0.991, real photos 0.994–0.987, and the synthetic photo and target-size result 0.933–0.942. After changing encoder parameters, `go test -run TestBenchmarkSet -v .` prints the comparison table; for a deliberate trade-off change, re-record the baseline with `-update-benchmark` and say why in the commit.

`bun run build` automatically unlocks the local signing keychain (`~/Library/Keychains/anypic-signing.keychain-db`, password `anypic-local`) and signs with the self-signed certificate “AnyPic Local Signing” stored there. The certificate identity is fixed, so the macOS screen-recording permission stays valid across rebuilds. CI builds no longer always sign ad hoc: release builds use the fixed release certificate described under “Release & CI”, and only smoke builds or manual branch builds without the secrets fall back to ad-hoc signing.

Cross-platform packaging (MyGo does not depend on cgo, so you can cross-build on macOS):

```bash
GOFLAGS=-tags=wasm2go bunx mygo build -platform darwin/universal,linux/amd64,windows/amd64
```

> Linux requires system WebKitGTK and Windows requires WebView2 (usually preinstalled on Windows 10/11); MyGo itself does not depend on cgo.

## Release & CI

The repository ships three GitHub Actions workflows:

- **`.github/workflows/ci.yml`**: on every push to `main` and on every pull request, runs `tsc`, `go vet`, `go test -race`, and a darwin/amd64 build smoke test.
- **`.github/workflows/release.yml`**: when a `v*` tag is pushed (or the workflow is run manually from the Actions page), builds `darwin/universal`, `linux/amd64` and `windows/amd64` on a three-OS build matrix and uploads the artifacts; tag builds also collect all artifacts into a draft GitHub Release with generated release notes — review and publish it.
- **`.github/workflows/pages.yml`**: when `site/` changes are pushed to `main` (or the workflow is run manually from the Actions page), publishes `site/` as-is to GitHub Pages (<https://kidultx.github.io/AnyPic/>). The site has no build step; to change the intro video, edit the storyboard in `site/video/src/index.html` and re-render following the instructions at the top of `site/video/render.mjs`.

CI and Release use `wasm2go` for Go checks and builds, then verify each binary's
tags and linked dependencies. Both architectures of macOS universal binaries
are inspected; a missing tag or a linked wazero dependency fails the build.

To release a new version:

```bash
# 1. update version in mygo.config.ts
# 2. commit and tag
git tag v0.1.1
git push origin main v0.1.1
# 3. wait for Actions to finish, then publish the draft in Releases
```

macOS release packages are signed with the fixed self-signed certificate “AnyPic Release Signing”, so their designated requirement stays `com.anypic.desktop` plus the certificate hash across versions and upgrades keep the Screen Recording permission. The certificate lives in two repository secrets, `MACOS_SIGNING_P12` (the p12 in base64) and `MACOS_SIGNING_PASSWORD`; `.github/workflows/release.yml` imports them into a temporary keychain before the macOS build and runs `.github/scripts/macos-verify-release.sh` afterwards to check the signatures of the `.app` and the DMG. The public certificate at `.github/macos-signing-cert.pem` is the expected signing identity, and CI verifies that the imported certificate matches it. Tag builds fail outright when the secrets are missing and never silently publish an ad-hoc build; manual `workflow_dispatch` runs fall back to ad-hoc with a warning. Replacing the certificate changes the designated requirement, so every Mac user must grant Screen Recording again: that is a breaking change. For notarized distribution, configure an Apple Developer certificate and `macos.notarize` for the repository.

The interface is organized around a flat set of design tokens (the UI language takes its cues from [magpie](https://github.com/yetone/magpie)) and has been statically audited with the app-scope rules of [Hallmark](https://github.com/Nutlope/hallmark), checking color tokens, contrast, focus and disabled states, overflow and ARIA. Hallmark is involved only in design review and does not ship in the build output.

## Supported formats & limits

- Input: JPG/JPEG, PNG (including APNG), WebP, GIF (including animated), BMP, TIFF/TIF, HEIC/HEIF (HEVC still primary images).
- Output: JPG, PNG, WebP (when JPG is selected, images with transparency are saved as PNG instead of being flattened onto a background); animated GIF / WebP are output as animated WebP; APNG and CMYK sources keep the original with an explanation.
- Up to 250 MB per file and 500 images per batch; the overflow count is reported.
- AVIF is not supported yet and is reported as skipped. Failed HEIC/HEIF decoding keeps a retryable error row explicitly naming the format. Encrypted files, image sequences and non-HEVC HEIF variants are among the [documented HEIC limits](docs/subsystems/heic.md).
- PNG output is a lossless re-encode; the encoder tries several filters inside the pixel-for-pixel check and keeps the smallest result (images over 16 million pixels, or images that are not 8-bit RGB, stay on the standard library's encoding). The quality slider has no effect, which is a limitation of the PNG format itself.
- Re-encoding keeps compatible ICC profiles. JPG output keeps JPEG/HEIC EXIF, removes GPS and resets Orientation to 1; other fields stay. HEIC EXIF is dropped and reported for PNG/WebP output. XMP, IPTC, comments and other metadata are not kept; metadata that cannot travel is reported on the result row.
- On Windows, captures default to AnyPic's own overlay; if the capture comes back all black (remote desktop, protected content, exclusive full-screen) or the overlay cannot start, AnyPic says so and falls back to the system Snipping Tool. The “Use the system screenshot tool” switch in Preferences → Screenshots keeps that path all the time.
- Before capturing on macOS, AnyPic checks the Screen & System Audio Recording permission (Screen Recording on older macOS). Without it AnyPic does not run the capture; it explains how to allow AnyPic in System Settings → Privacy & Security → Screen & System Audio Recording (if AnyPic is already switched on but this message still appears, select it and click “−” to remove it, then try again and allow it; quit and reopen AnyPic afterwards). The “Can't capture? Check screen recording permission” button in Preferences → Screenshots (「无法截图？检查屏幕录制权限」) opens that setting directly. Release builds are signed with a fixed self-signed certificate, so the permission survives upgrades; when upgrading from 0.1.7 or earlier, allow it once more when AnyPic asks. When building from source, configure the fixed signing identity described under “Verification & packaging” above, otherwise you have to re-authorize after every rebuild; for public distribution, switch to a Developer ID certificate and notarize. Linux needs one of gnome-screenshot, spectacle, or grim + slurp + wl-copy.

## Project structure

```text
main.go            app entry point, window, native menus, tray and command events
compressor.go      image queue, compression pipeline, previews, export, settings persistence
watch_folder.go    folder polling, stability/deduplication, snapshots, automatic saving and lifecycle
outcome.go         immutable compression results, stable reasons and IPC snapshots
quality.go         target-size quality search and SSIM quality measurement
metadata.go        colour-profile compatibility check and passthrough, selective EXIF, lossless PNG pixel check
heic.go            HEIC/HEIF decoding, auxiliary-alpha path, EXIF orientation correction and failure diagnostics
heic_metadata.go   HEIF primary properties, Exif items, ICC wrapping, sequence and protection detection
png_lossless.go    pure-Go PNG filter search used by lossless output (standard library kept as baseline)
clipboard.go       result copying, clipboard overwrite guard and Markdown links
animation.go       animated-image frame counting (GIF/WebP/APNG, sniffed by content): walks the file structure without decoding pixels
screenshot.go      hotkey screenshots, clipboard image capture and screenshot archiving
overlay.go         cross-platform core of the Windows region selector: selection state machine, DIP→physical conversion, black-frame check
overlay_windows.go Windows overlay windows and GDI screen capture (build-tagged; GDI portion adapted from kbinani/screenshot, MIT, see LICENSE-kbinani-screenshot.txt)
overlay_other.go   no-op implementation for non-Windows platforms
overlay_test.go    coordinate conversion, black-frame detection and cancel-path tests
decorate.go        screenshot beautification: corner radius, border, shadow and background
patterns.go        backdrop patterns: the 15 code-drawn day-card fills
backgrounds.go     photo backdrops: four embedded day-card photos, blur/dim and thumbnails
updater.go         in-app updates: check for new versions, download installers, quit and open them when installing
compressor_test.go backend tests
screenshot_test.go screenshot and settings-normalization tests
i18n.go            language resolution, the Go-side tr() and the stable error codes the page matches
locales/           Chinese and English message catalogs (zh-Hans.json / en.json) and the generated Go accessors
index.html         app UI markup
src/main.ts        state management, rendering and interaction
src/watch-folder.ts watched-folder preferences, counts, errors, capacity notices and browser demo
src/outcome.ts     read-only results and shared passthrough, quality, target-miss and error presentation
src/i18n.ts        page language choice, data-i18n markup filling and error codes
src/locales.ts     typed message accessors generated from locales/*.json
src/style.css      design system and responsive layout
src/mygo.ts        MyGo-generated type-safe IPC client
mygo.config.ts     app name, identifier, version and build config
.github/workflows  CI and release workflows
docs/              UI screenshots and subsystem notes
testdata/benchmark/ fixed compression benchmark images, generator and baseline.json
testdata/issue-51/  real HEIC photos, orientation/alpha/corrupt fixtures and source licenses
site/              static website (GitHub Pages), no build step
site/video/        rendered intro video, plus its storyboard (src/) and render script (render.mjs)
```

## Open-source credits

- [MyGo](https://github.com/egoist/mygo) — MIT
- [disintegration/imaging](https://github.com/disintegration/imaging) — MIT
- [gen2brain/webp](https://github.com/gen2brain/webp) — BSD-3-Clause, includes [libwebp](https://chromium.googlesource.com/webm/libwebp) (BSD-3-Clause)
- [gen2brain/heic](https://github.com/gen2brain/heic) — MIT; its pure Rust HEIC decoder's WASM is transpiled to pure Go with [wasm2go](https://github.com/ncruces/wasm2go) and compiled into the app
- [gen2brain/h265](https://github.com/gen2brain/h265) — MIT; pure Go decoding for transparent HEIC, with upstream decoder notices retained
- [golang.org/x/image](https://pkg.go.dev/golang.org/x/image) — BSD-3-Clause
- [kbinani/screenshot](https://github.com/kbinani/screenshot) — MIT (Copyright (c) 2016 kbinani; the GDI capture in the Windows selector is adapted from its windows.go; full license in [LICENSE-kbinani-screenshot.txt](LICENSE-kbinani-screenshot.txt))
- [magpie](https://github.com/yetone/magpie) — UI language reference (its code is not included)
- [magpie-community/plugins](https://github.com/magpie-community/plugins/tree/main/packages/day-card) — the four photo backdrops in the beautify workspace, MIT (Copyright (c) 2026 magpie-community contributors; the upstream NOTICE excludes only the Amp logo, the photos are covered; embedded unchanged, see [resources/backgrounds/NOTICE](resources/backgrounds/NOTICE))

AnyPic's interface and implementation are original to this project and released under the [MIT](LICENSE) license.
