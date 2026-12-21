# HEIC migration pixel reference (#54)

`portrait-wasm2go.png` is the complete 240×320 RGB result of decoding
`../issue-51/portrait-orientation-6.heic` with `github.com/gen2brain/heic v0.7.2`
and `GOFLAGS=-tags=wasm2go`, forcing its embedded backend before #54's migration.
It contains the old decoder's pixels without JPEG encoding or resizing.

The HEIC is derived from the real iPhone 13 Pro Max image contributed to
[ianare/exif-samples](https://github.com/ianare/exif-samples/blob/5332a9cf0220e9c6c93f88a187daa90808051e10/heic/mobile/iphone_13_pro_max.HEIC).
The contributors are credited under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/);
this decoded derivative uses the same licence. The source, derivation and
original fixture notes are in [issue-51/README.md](../issue-51/README.md).

The new decoder is allowed to differ in YUV→RGB rounding. The regression checks
AnyPic's existing 0.98 SSIM tier and the report's measured mean RGBA difference
below one 8-bit code value. The report averages unchanged alpha too: this
portrait has mean RGB 1.273/255 but mean RGBA 0.955/255; both are logged.
The test does not require equality between decoders.
PNG output must still reproduce the new decoder's own pixels exactly.

No actual 10-bit HEIC was supplied. NRGBA64 downstream tests use an explicitly
synthetic image and PNG carrier, not a fabricated HEIC bitstream. Transform
variants reuse issue-51's real HEVC bytes and change only irot/imir and EXIF.
