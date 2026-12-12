# HEIC/HEIF fixtures for #51

报告者没有提供原图。这里保留真实 HEVC 图像数据、HEIF 容器、方向、ICC 和
GPS 特征；方向变体仅改元数据，不把 JPEG/PNG 改后缀冒充 HEIC。正常测试
只读这些固定文件，变体与输出都写 `t.TempDir()`，不下载、不读用户图片。

## 真实照片与许可

来自 [ianare/exif-samples](https://github.com/ianare/exif-samples)，固定源提交
`5332a9cf0220e9c6c93f88a187daa90808051e10`。
上游 [README](https://github.com/ianare/exif-samples/blob/5332a9cf0220e9c6c93f88a187daa90808051e10/README.rst)
将用户贡献图像声明为 [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/)。
这些照片及其缩放/元数据变体按同一许可使用；署名为 exif-samples 的图像
贡献者，源链接如下。测试代码和应用代码仍按项目自身许可。

| 本地文件 | 来源与特征 | 修改 |
| --- | --- | --- |
| `iphone-portrait-12mp.heic` | `heic/mobile/iphone_13_pro_max.HEIC`；iPhone 13 Pro Max，2,182,707 B，3024×4032 显示像素，Orientation=6、irot=3、Apple RGB ICC | 原始字节不变；12MP 解码和性能基准 |
| `gps-icc.heic` | `heic/IMG_5195.HEIC`；iPhone 11 Pro Max，833,284 B，2566×3313，Orientation=1、GPS 经纬度/高度、Apple RGB ICC | 原始字节不变；验证 GPS 清洗和 ICC 原始字节 |
| `portrait-orientation-6.heic` | 12MP 照片的 320×240 编码主图、240×320 显示，EXIF=6 与 irot=3 同时存在 | macOS `sips --resampleWidth 320` 生成真实 HEIC；用于避免双转与元数据测试 |
| `portrait-large.heic` | 同一照片的 640×480 编码主图、480×640 显示 | `sips --resampleWidth 640`；验证队列的 320px 缩放下限、缩略图与完整导出 |
| `orientation-1.heic` | 与 320px 竖拍样本具有完全相同的压缩图像数据 | 仅将主图 irot 改成 0，TIFF Orientation 改成 1；测试按大端字节偏移 1160 生成 1–8 方向变体 |

原文件：

- [iPhone 13 Pro Max](https://github.com/ianare/exif-samples/blob/5332a9cf0220e9c6c93f88a187daa90808051e10/heic/mobile/iphone_13_pro_max.HEIC)
- [IMG_5195.HEIC](https://github.com/ianare/exif-samples/blob/5332a9cf0220e9c6c93f88a187daa90808051e10/heic/IMG_5195.HEIC)

## 其他真实编码样本

- `still.heic`：`github.com/gen2brain/heic v0.7.2/testdata/test8.heic`，真实
  512×512 HEVC 编码，未修改；用于最小解码与普通压缩回归。
- `corrupt.heic`：上述文件的前 96 字节，截断在 `meta` 内。保留 HEIF 文件头，
  但无法解码配置和像素；验证错误行不被跳过，并能在换成有效文件后重试。
- `sequence.heic`：同版本的 `testdata/anim.heic`，17 帧、176×128。
  原始字节不变；验证不能把 HEIC 序列静默转成首帧 JPG。
- 上述 gen2brain 样本按其 MIT 许可使用，完整署名与许可在
  [LICENSE-gen2brain.txt](LICENSE-gen2brain.txt)。
- `alpha.heic`：本机合成 96×64 RGB 渐变的透明图后，通过 macOS 15.4.1
  `sips -s format heic` 生成；alpha 辅助层是 0 / 128 / 255 三条竖带。
  原始 PNG 见 `alpha-source.png`。用系统 ImageIO 转回 PNG，逐像素确认
  alpha 值未变；HEVC 有损色彩不要求与源 PNG 字节一致。
  原始 WASM 会把 (0,0) 的 alpha=0 解成 160，而纯 Go 透明路径正确。
  这份合成素材按项目 MIT 许可使用。

加密声明测试未提供真实加密文件：它保留真实照片的 HEVC bitstream，仅把
主图 `infe.item_protection_index` 从 0 改为 1，证明不能忽略保护声明。
Exif item 关联测试同样只改 `cdsc` 引用，证明不能借用其他 item 的方向。

## 方向与输出的独立判据

`TestIssue51EXIFAllEightOrientations` 解码 Orientation=1 的实拍基准，再逐像素
用独立的坐标表计算 1–8 方向应该读取哪个源坐标，比较 RGBA；预期值不调用
生产代码或 imaging 的旋转函数。5–8 方向必须交换宽高。
`TestIssue51EXIFOrientationResetInJPEG` 再覆盖 8 个 JPG 输出，独立读取 TIFF
标签确认方向写为 1；GPS/ICC 输出检查也使用独立的 JPEG/TIFF 读取器。
所有 HEIC 样本和变体的原文件都保持不变。
