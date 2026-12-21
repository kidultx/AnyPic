# HEIC/HEIF 输入（#51、#54）

## 职责边界

[heic.go](../../heic.go) 接入 HEIC/HEIF 解码、补偿 EXIF 方向和归类失败；
[heic_metadata.go](../../heic_metadata.go) 读取 ISO BMFF 主图属性、Exif item、
ICC 与保护/序列声明。压缩、目标体积、缩放、预览、美化、打码和导出沿用
[压缩管线](compressor.md)，不增加输出格式、设置或用户文件写入口。

HEIC/HEIF 是输入格式，自动输出不透明 JPG / 透明 PNG，也可显式选 WebP。
转换可能比原 HEIC 更大，按实际体积展示，不把输出伪装成 HEIC。

## Source of truth

- 普通照片、网格与 alpha 辅助层统一使用
  `github.com/gen2brain/h265 v0.3.3/heic`。它是独立的纯 Go HEVC 解码器，
  不加载 libheif，不运行 WASM，不生成 JIT 页，也不需要 cgo 或额外安装。
  #54 按依赖替代调研移除了已归档的 `gen2brain/heic v0.7.2`，原 alpha
  后端从 h265 v0.3.2 升到 v0.3.3；不再选择两条解码路径。
- 像素解码显式传 `Options{AutoRotate: true, Threads: 1}`。AutoRotate 的
  默认值为 false；必须启用，才能应用容器 clap/irot/imir。每张解码限一个
  线程，批量并发沿用现有最多 3 个 worker，避免每张再展开整个 CPU 的线程数。
- h265 的 `DecodeConfig` 返回存储尺寸，不应用容器旋转。AnyPic 只读取
  主图在 ipma 中关联的 irot：值 1/3 交换宽高，值 0/2 不交换；imir 只
  镜像，不交换宽高。非零 irot 或 imir 优先于 EXIF；没有非恒等容器
  变换时，再按 EXIF Orientation 5–8 交换配置宽高，避免旋转两次。
- 容器变换由 h265 应用；EXIF-only 的 1–8 方向由 AnyPic 补偿。
  NRGBA64 的 EXIF 变换逐像素复制全部 8 字节，保留低位和透明 RGB，
  避免 imaging 的 8-bit NRGBA 工作图丢失高位深输入。
- ICC 只取主图关联的 colr profile，原始字节按输出容器封装。Exif 从
  iinf/iloc 定位，继续复用 `sanitizeEXIF` 清洗 GPS 与方向。h265 的 RGB
  转换使用文件声明的 nclx 矩阵/范围，Primaries/Transfer 不额外转换。
  ICC 保留不是完整的 HDR 或色彩管理承诺。
- `.heic` / `.heif` 的选择器、文件夹收集、关联和内容嗅探保持原有行为；
  AVIF 仍不支持，不能把通用 HEIF 容器里的 AV1 冒充 HEVC。

### 构建与签名守卫

[package.json](../../package.json)、[ci.yml](../../.github/workflows/ci.yml)、
[release.yml](../../.github/workflows/release.yml) 已移除 HEIC 所需的
`GOFLAGS=-tags=wasm2go`。MyGo 仍为生产包添加 mygo_noinspector，HEIC
不需要特殊标签；WebP 保持原依赖，本次只迁移 HEIC。

[check-heic-build](../../tools/check-heic-build/main.go) 要求产物
`CGO_ENABLED=0`、链接 h265 模块和 h265/heic 包，不含旧 gen2brain/heic
或 wazero。Build info 只列模块，因此还检查 Go 保留的包名符号；
macOS universal 的两个 Mach-O slice 分别验证，不能只读一种架构。

#51 的签名进程回归继续保留：v0.1.20 曾因 wazero 的 JIT 可执行页被
hardened runtime 拒绝而出现 `SIGKILL (Code Signature Invalid)` /
`CODESIGNING Invalid Page`；v0.1.21 用 wasm2go 修复，#54 进一步移除
整个旧 HEIC 后端。当前回归验证 h265 在签名进程中处理 JPEG、HEIC、
12MP 竖拍、预览/导出和 alpha 辅助层，签名策略与 entitlement 没有变更。

## 主要运行路径

1. `collectImages` 接受 HEIC/HEIF，`decodeImageConfig` 返回方向正确的尺寸。
   配置失败也加入队列并保留失败 Outcome，不计成不支持的格式。
2. 缩略图、压缩、预览与美化入口都经 `decodeImage` / `decodeHEIC`：先拒绝
   序列/保护声明，再 h265 解码和容器变换，最后按需要补偿 EXIF 方向。
3. `compressOne` 读原元数据，可选缩放，检查真实 alpha，编码或搜索目标
   质量，附加元数据，过 PNG 逐像素守卫并写会话临时文件。目标预算包含
   ICC/EXIF 的附加体积，不能靠丢弃元数据达标。
4. 美化/打码读取同一份方向正确的源图，独立生成 PNG，沿用原有导出。

### 元数据去向

| 输出 | ICC | EXIF / GPS |
| --- | --- | --- |
| JPG | 兼容时原始 profile 封装进 APP2 | 可解析且装得进 APP1 时保留；Orientation=1，GPS 目录及坐标清空 |
| PNG | 兼容时原始 profile 封装为 iCCP | EXIF 移除并标注；可确认 GPS 时同时报告移除 |
| WebP | 不写入，报告 ICC 未写入 | EXIF 移除并标注；可确认 GPS 时同时报告移除 |

不兼容 ICC、XMP 等 MIME 元数据、无法解析或封装的元数据均报告移除。
meta / Exif item 扫描上限 16 MiB；支持文件内 extent、idat 和多 extent，
不跟随外部数据引用。未解析的 EXIF 不原样写入，JPEG APP1 仍受约 64 KiB 限制。

## 状态转换

- 有效输入 → ready → working → encoded；HEIC 不产生同格式 passthrough。
- 配置或像素失败 → error / failed，沿用 `decode_corrupt`；底层诊断以
  HEIC 开头，页面按中英文专用文案显示。`CompressFailed` 只重试失败行。
- 序列或保护声明明确失败，不交付首帧，不忽略 item_protection_index。
  批次取消仍须等当前解码返回，h265 没有批次 context 接口。

## 像素回归与高位深

2026-12-21，将 #54 迁移前的旧解码结果保存为 PNG，再用实际 AnyPic
新解码入口对比；alpha 的旧参考是原有 h265 v0.3.2 路径。

| 真实样本 | mean RGB /255 | mean RGBA /255 | max /255 | AnyPic SSIM |
| --- | ---: | ---: | ---: | ---: |
| still.heic | 0.532831 | 0.399623 | 26 | 0.99945629 |
| orientation-1.heic | 1.273069 | 0.954801 | 38 | 0.99977345 |
| portrait-orientation-6.heic | 1.273069 | 0.954801 | 38 | 0.99977345 |
| portrait-large.heic | 0.898857 | 0.674143 | 30 | 0.99976829 |
| iphone-portrait-12mp.heic | 0.272731 | 0.204548 | 24 | 0.99984826 |
| gps-icc.heic | 0.210994 | 0.158246 | 27 | 0.99957767 |
| alpha.heic | 0 | 0 | 0 | 1.00000000 |

新旧照片不是逐像素一致，YUV→RGB 的舍入/矩阵实现有差别。调研报告的
mean 把不变的 alpha 也算在内，不能据此说所有 RGB 均值都低于 1/255。
现有 SSIM 0.98 / 0.92 分档、基准集容差和 PNG 精确像素守卫均未放宽。
7 份样本的 PNG 往返都与新解码像素精确相等；alpha 三档仍为 0/128/255。

永久回归保留一份小竖拍旧解码 PNG，见
[testdata/issue-54](../../testdata/issue-54/README.md)；来源与许可证沿用
[issue-51](../../testdata/issue-51/README.md)。其 SSIM 必须达到现有
0.98 分档，RGBA mean 沿用报告 <1/255 的口径，并单独记录 RGB mean。

h265 对 >8-bit 返回 NRGBA64。合成图像类型测试覆盖 8 个 EXIF 方向的
低位/透明 RGB、16-bit PNG 与像素守卫、alpha 识别、SSIM、队列、缩略图、
预览、导出，以及 imaging 缩放和 JPG/WebP 编码。未缩放的 PNG 保留 16 位；
imaging 的缩放/美化工作图、JPG/WebP 输出仍为 8 位。**没有真实 10-bit
HEIC fixture**，合成 PNG 载体不能证明真实 10-bit/HDR HEIC 全链路。

## 性能实测与批量体验

2026-12-21，macOS 15.4.1、Intel Core i5-8500B @ 3.00 GHz、6 逻辑 CPU，
Go 1.27.3 / darwin amd64。真实 iPhone 13 Pro Max HEIC，2,182,707 B，
3024×4032（12,192,768 像素），Orientation=6。暖机后 3 次平均，无 race，
独立运行；只计解码，不含读取、编码、SSIM、元数据或界面时间。

| 后端 | 12MP 解码 | Go B/op | allocs/op |
| --- | ---: | ---: | ---: |
| 迁移前 heic v0.7.2 / wasm2go | 1961.267 ms | 58,359,477 | 59 |
| h265 v0.3.3 / 单线程（应用实际选项） | 646.409 ms | 121,789,562 | 26,540 |
| h265 v0.3.3 / 默认线程（本机 6 线程） | 211.661 ms | 129,713,245 | 26,905 |

本次单线程约快 3.03 倍，默认线程约快 9.27 倍；不能承诺所有平台或整个
批次达到同样倍数。Go 分配统计增加，旧 wasm2go 暖机后复用的线性内存
不计入 B/op；不能据此断言进程峰值内存增加多少，峰值未测。缩略图、
压缩和预览仍会重复解码，没有新增缓存或极速模式。

相同 MyGo 0.6.4 生产参数（CGO_ENABLED=0、-trimpath、-s -w，版本
0.1.21、ad-hoc 签名），macOS amd64 可执行文件从 20,750,288 B 降至
17,578,016 B，减少 **3,172,272 B（3.03 MiB，15.29%）**。新文件取自
universal 的 amd64 slice，旧文件为迁移前的 amd64 构建；不是用两种
架构的合计或 DMG 压缩率作比较。测试 PNG 不嵌入应用。

## 重要约束与已知限制

- 图像与元数据只在本机处理；h265/heic 和 hevc 没有网络导入或上传路径，
  输出与设置位置沿用不变量 1–6。
- 不解密保护文件，不支持 HEIC 序列/配套视频；多个静态 item、网格和
  辅助图仍以主图为输入。AV1/AVIF、JPEG 等非 HEVC 变体不在范围内。
- h265 拒绝 cross-component prediction、RDPCM、CABAC bypass alignment
  等尚未支持的 range extension 工具。此限制现在适用于普通照片和透明图；
  不再有系统 libheif 或旧 WASM 作为第二后端，失败保留可重试的错误行。
- 不保证所有厂商变体、HDR/增益图、深度/人像辅助数据。真实高位深 HEIC
  未验证；有兼容 ICC 时保留，没有 ICC 时不根据 nclx 合成 profile。
- 超过扫描/封装上限或有外部引用的元数据不会原样携带，移除并标注。

## 验证命令与证据

```sh
go test -count=1 -run '^TestIssue(51|54)' -v . ./tools/check-heic-build
CGO_ENABLED=0 go test -run '^$' -bench '^BenchmarkIssue51HEIC12MP$' -benchtime=3x -count=1 .
go vet ./...
go test -race -count=1 -timeout 25m ./...
CGO_ENABLED=0 go test -count=1 -timeout 25m ./...
bun run typecheck
bun test
bun run generate
bun run generate
CGO_ENABLED=0 CI=1 bunx mygo build -platform darwin/universal,linux/amd64,windows/amd64 -sign -
go run ./tools/check-heic-build build/darwin-universal/AnyPic.app/Contents/MacOS/AnyPic \
  build/linux-amd64/anypic build/windows-amd64/AnyPic.exe
bun run build
```

[TestIssue51HardenedRuntimeHEIC](../../heic_runtime_issue51_darwin_test.go)
将当前测试二进制装入 t.TempDir 的 `.app`，执行
`codesign --force --deep --sign - --options runtime`，核验后启动子进程。
真实监听服务先保存 JPEG 再保存 HEIC，随后验证 12MP、队列预览/导出与
alpha；不再通过 ForceWasmMode 选择后端。设置、输入/输出都在临时目录。

[迁移测试](../../heic_migration_issue54_test.go) 在保留旧尺寸逻辑时抓住
90°/270° 与两份真实竖拍的错误尺寸；在旧 EXIF 实现上抓住 7 个方向的
NRGBA64 降位。恢复后又人工关闭 AutoRotate、遗漏 irot、让 imir 交换尺寸、
禁用高位深变换、让像素比较只读高 8 位、让包符号扫描丢失分块重叠，
6 种变异均被运行时断言抓住。

Windows/Linux 原生运行和真实 10-bit HEIC 未在本机验证。三平台交叉构建
已通过并提供编译证据，四个 GOOS/GOARCH 均通过 HEIC 后端守卫。本机没有
NSIS，MyGo 明确跳过 Windows 安装器；Windows 只验证了 exe 编译，macOS
DMG 与 Linux deb/tar.gz 已生成。界面没有改变，没有重做 demo 主题检查。
