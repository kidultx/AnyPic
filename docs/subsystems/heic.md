# HEIC/HEIF 输入（#51）

## 职责边界

[heic.go](../../heic.go) 接入 HEIC/HEIF 解码、补偿 EXIF 方向和归类解码失败；
[heic_metadata.go](../../heic_metadata.go) 读取 ISO BMFF 主图属性、Exif item、
ICC 与保护/序列声明。压缩、目标体积、缩放、预览、美化、打码和导出仍使用
[压缩管线](compressor.md)，不增加输出格式、设置或用户文件写入口。

HEIC/HEIF 是输入格式，自动输出不透明 JPG / 透明 PNG，显式选择 WebP 也可用。
跨格式转换可能比原 HEIC 更大，行内按实际体积展示；不会把这种转换称为
「原图已最优」，也不会把输出文件伪装成 HEIC。

## Source of truth

- 普通静态 HEVC 主图用 `github.com/gen2brain/heic v0.7.2`：先经 purego
  尝试加载本机 libheif；系统库不可加载时用 `wasm2go` 转译的纯 Go 后端，
  即依赖自带的 `decode_wasm2go.go` 与 `libheic.go`，随应用一起编译。
  三平台都不需要 cgo，也不要求用户另装解码器。
- 含透明辅助层的 HEIC 用 `github.com/gen2brain/h265 v0.3.2/heic` 的纯 Go
  解码器，启用容器变换、每张限制为一个解码线程。原因是 v0.7.2 WASM 在
  真实 HEIF alpha 辅助层上会返回错误透明度：本机 ImageIO 验证的 fixture
  左侧应为 alpha=0，WASM 返回 160；中间应为 128，也返回不稳定值。
  独立解码辅助层仍有同样问题，不能靠「输出改为 PNG」解决。
  `TestIssue51TransparentHEICKeepsActualAlpha` 逐像素验证三档 alpha，之后
  再验证 PNG 的所有像素与解码结果一致。普通照片继续走 libheif/wasm2go。
- `.heic` / `.heif` 加入文件选择器、文件夹收集和系统文件关联；大小写不影响
  扩展名识别。解码入口嗅探 `ftyp` 的 HEVC / 通用 HEIF 品牌，AVIF 仍不在
  支持名单中，不能把另一个 HEIF 编码格式当成 HEVC。
- HEIF 容器 `irot` / `imir` 已由解码器应用。主图存在非零旋转或镜像时，
  不再叠加 EXIF Orientation；否则按 JPEG 同样的 1–8 方向规则旋转或翻转
  像素。缩略图、配置尺寸、压缩和预览一致，避免竖拍躺倒或被旋转两次。
- ICC 只取主图在 `ipma` 中关联的 `colr` profile，不取缩略图的配置。
  原始 ICC 字节按输出容器封装，不做额外色彩转换。Exif 从 `iinf` / `iloc`
  定位，读取 TIFF 原始字节，复用 `sanitizeEXIF` 清洗 GPS 和方向。

### 构建标记与 hardened runtime

v0.1.20 的 CI macOS 包有 hardened runtime，HEIC 缺少系统 libheif 时走
上游默认的 `decode_wazero.go`。wazero 默认 JIT 编译 WASM，生成的可执行页
被 hardened runtime 拒绝；内核直接以 `SIGKILL (Code Signature Invalid)` /
`CODESIGNING Invalid Page` 终止进程，Go 的错误处理无法接住。无 runtime 的
本地包和常规单元测试不会暴露这个问题。2026-12-17 的三份现场报告与本机
2026-12-19 的签名回归报告具有相同的异常类型和终止原因。

- [package.json](../../package.json) 的 `dev`、`build` 脚本设置
  `GOFLAGS=-tags=wasm2go`。MyGo 0.6.4 的 `goCommandContext` 继承环境，
  `productionTags` 把它合入自己的 `mygo_noinspector`，实际产物记录为
  `-tags=wasm2go,mygo_noinspector`。配置文件由独立 JS 子进程求值，因此
  不靠 `mygo.config.ts` 修改父进程的环境。
- [ci.yml](../../.github/workflows/ci.yml) 与
  [release.yml](../../.github/workflows/release.yml) 在构建 job 的 `env` 设置
  同一个 `GOFLAGS`，覆盖 generate、vet、race 测试及 darwin/universal、
  linux/amd64、windows/amd64 的 MyGo 构建。Windows 不需要 Unix shell 的
  环境变量赋值语法。
- [check-heic-build](../../tools/check-heic-build/main.go) 在构建后读取 Go
  build info，要求含 `wasm2go` 标签、链接 HEIC 且不链接 wazero；universal
  二进制每个 Mach-O slice 分别检查，不能只检查 `go version -m` 返回的一种
  架构。`go.mod` 中的 wazero 间接依赖仍是上游可选后端的模块声明，不代表
  应用二进制链接了它。

wasm2go 不生成 JIT 页，不需要可执行内存权限。沿用原有签名策略，不增加
entitlement；不回退到默认 wazero 后端。透明辅助层、方向、元数据与输入
限制沿用原有契约。

## 主要运行路径

1. `collectImages` 接受 HEIC/HEIF → `decodeImageConfig` 读取尺寸。
   配置失败也加入队列，立即保留失败 Outcome，不作为「不支持的格式」跳过。
2. `makeThumb` / `compressOne` / `previewImage` / 美化入口 → `decodeImage`
   → `decodeHEIC` → 检查序列、保护声明 → 选择解码器 → 必要时补偿 EXIF。
3. `compressOne` 读原始元数据 → 可选缩放 → 检查实际 alpha → 选择 JPG / PNG /
   WebP → 编码或搜索目标质量 → 附加元数据 → PNG 逐像素守卫 → 写会话临时文件。
   目标预算先减 ICC/EXIF 的真实附加体积，不能靠丢弃元数据来达标。
4. `PreviewDecorated` 和 `DecorateItem` 读取同一份方向正确的源图，再打码和
   装饰；应用后生成独立 PNG，随后沿用原有压缩与导出流程，原 HEIC 不变。

### 元数据去向

| 输出 | ICC | EXIF / GPS |
| --- | --- | --- |
| JPG | 与输出色彩空间兼容时，原始 profile 分段封装进 APP2 | 可解析且装得进 APP1 时保留；Orientation=1，GPS 目录及坐标字节清空 |
| PNG | 与输出色彩空间兼容时，原始 profile 封装为 iCCP | EXIF 全部移除并标注；可确认源有 GPS 时同时报告 GPS 已移除 |
| WebP | 仍不写入；行内报告「ICC 未写入（WebP）」 | EXIF 全部移除并标注；可确认源有 GPS 时同时报告 GPS 已移除 |

不兼容的 ICC 被丢弃并命名其色彩空间。XMP 等 MIME 元数据、无法解析或无法
封装的 EXIF/ICC 同样报告移除。元数据扫描最多保留 16 MiB 的 `meta` 或 Exif
item；支持文件内 extent 与 `idat`、多 extent 拼接，不跟随外部数据引用。
未能读取的 EXIF 不会原样写入输出，避免把未清洗的 GPS 带走。JPEG EXIF 仍受
单个 APP1 段的约 64 KiB 上限约束。

## 状态转换

- 有效输入 → ready → working → encoded；HEIC 不产生同格式 passthrough。
- 配置或像素解码失败 → error / failed，仍是既有 `decode_corrupt` 原因。
  `ErrorDetail` 保留 `HEIC:` 开头的底层诊断；Go 与页面在显示时取中英文
  HEIC/HEIF 专用文案，不把未知变体笼统说成「不支持的格式」。
- `CompressFailed` 重置原错误行并重试，已完成的图片不重新编码。
  测试先用损坏文件失败，再替换为有效 HEIC，证明同一个 ID 恢复为 JPG 输出。
- 序列或保护声明 → 明确失败；不能把序列的首帧当作成功静态结果交付，也
  不能忽略 `item_protection_index`。压缩取消仍按原契约处理；解码器内部没有
  可传入的批次 context，取消需要等待当前解码返回后才生效。

## 性能实测与批量体验

2026-12-19，macOS 15.4.1、Intel Core i5-8500B @ 3.00 GHz、6 个逻辑 CPU，
Go 1.27.3 / darwin amd64。真实 iPhone 13 Pro Max HEIC，文件 2,182,707 字节，
主图 3024×4032（12,192,768 像素），Orientation=6。

| 路径 | 12MP 解码耗时 | 测量条件 |
| --- | --- | --- |
| 修前 wazero JIT | **2.298 秒/张** | 解码器暖机后 3 次平均，`2298204102 ns/op`，无 race，独立运行 |
| wasm2go 纯 Go | **2.012 秒/张** | 相同条件，`2012251664 ns/op`；本次比修前快约 12.44% |
| 系统 libheif | **未测** | 本机没有可加载的 libheif；正常构建的 `heic.Dynamic()` 返回加载错误 |

2026-12-12 的旧 WASM 记录为 2.271 秒/张，与此次修前对照接近；不能把一次
三次平均的差值视为每个平台都保证的提升。

基准先把样本读入内存并暖机，再计 `heic.Decode`；不含磁盘读取、JPG/PNG
编码、SSIM、元数据封装或界面时间。wasm2go 的 Go 分配统计为
58,359,482 B/op、59 allocs/op（修前 58,359,626 B/op、71 allocs/op）；
不包含暖机后复用的解码器线性内存，不能把它当作进程峰值内存。

这个速度会影响大批量体验。当前入队生成缩略图也需要完整解码，压缩与预览
再次读取源图时还会解码；已有最多 3 个 worker 不等于耗时能线性除以 3。
大量 12MP HEIC 应预期等待数分钟，完整批次耗时没有实测，不能承诺为上述
单张数字的简单倍数。没有增加缓存、极速模式或额外设置。

相同 MyGo 0.6.4 生产构建参数（`CGO_ENABLED=0`、`-trimpath`、`-s -w`、
版本 0.1.20），macOS amd64 二进制都重新签成 ad-hoc + hardened runtime：
修前 20,537,840 B，wasm2go 20,750,288 B，增加 **212,448 B（207.47 KiB，
1.03%）**。这是可执行文件的比较，不是 DMG 压缩率或源代码文件体积。
依赖中约 2.5 MB 的转译 Go 源码不作为新文件复制进仓库，固定测试样本也
不嵌入应用。

## 重要约束与已知限制

- 全部图片和元数据只在本机读取、处理；两个解码依赖没有图片上传路径，
  内嵌 Go 解码器不接入网络或外部文件系统，设置和输出位置沿用不变量 1–6。
- 不解密受保护的 HEIC/HEIF；存在非零保护索引时明确失败。
- 不支持 HEIC 图像序列/视频轨道；检测 `moov` 后失败，绝不只交付第一帧。
  多个静态 item、网格和辅助图像仍以主图为输入，不导出整个照片集合。
- HEIF 是容器。AV1/AVIF、JPEG 等非 HEVC 编码变体不在本次范围内；AVIF
  扩展名仍提示跳过，HEIC/HEIF 文件内不支持的编码会显示解码失败。
- 不保证覆盖所有 HEVC 编码工具、位深、色度采样或厂商变体。透明图的纯 Go
  后端会拒绝不支持的 cross-component prediction、RDPCM、CABAC bypass
  alignment 等 range extension 工具，而不是猜着解码。
- 常规 libheif/wasm2go 路径提供 8-bit 显示像素；不承诺保留 HDR 显示效果、
  高位深原始数据、增益图、深度/人像辅助数据或 Live Photo 的配套视频。
  有 ICC 时按兼容规则保留；只有 nclx 色彩描述时不合成 ICC，不能把它
  宣传为完整的 HDR 或广色域色彩管理。
- 系统库可加载但无法解码某个变体时，上游库不保证再试 wasm2go；仍保留可
  重试的 HEIC 错误行。内嵌后端自动回退保证的是「系统库不可加载」的情况。
- 元数据不能解析、超过扫描/封装上限或使用外部/间接数据引用时，无法
  原样携带的部分会被移除并标注。不会为了带走元数据去访问其他位置。

## 验证命令与证据

```sh
export GOFLAGS=-tags=wasm2go
go test -run '^TestIssue51' -count=1 -v .
GOFLAGS=-tags=wasm2go,nodynamic CGO_ENABLED=0 go test -run '^TestIssue51' -count=1 .
GOFLAGS=-tags=wasm2go,nodynamic CGO_ENABLED=0 go test -run '^$' \
  -bench '^BenchmarkIssue51HEIC12MP$' -benchtime=3x -count=1 .
# 有可加载 libheif 的机器：不加 nodynamic，基准日志会说明实际后端。
go test -run '^$' -bench '^BenchmarkIssue51HEIC12MP$' -benchtime=3x -count=1 .
CGO_ENABLED=0 GOOS=windows GOARCH=amd64 go build -o build/anypic-heic-windows.exe .
CGO_ENABLED=0 GOOS=linux GOARCH=amd64 go build -o build/anypic-heic-linux .
CGO_ENABLED=0 GOOS=darwin GOARCH=arm64 go build -o build/anypic-heic-darwin .
CI=1 bunx mygo build -platform darwin/universal,linux/amd64,windows/amd64 -sign -
go run ./tools/check-heic-build build/darwin-universal/AnyPic.app/Contents/MacOS/AnyPic \
  build/linux-amd64/anypic build/windows-amd64/AnyPic.exe
go vet ./...
go test -race -count=1 -timeout 25m ./...
CGO_ENABLED=0 go test -count=1 -timeout 25m ./...
bun run typecheck
bun test
bun run generate
bun run generate
```

### macOS 签名复现与回归

```sh
# 旧构建标记：预期 FAIL，JPEG 成功后 HEIC 子进程 signal: killed。
GOFLAGS= go test -count=1 -run '^TestIssue51HardenedRuntimeHEIC$' -v .
# 新构建标记：同一个签名和监听场景应 PASS。
GOFLAGS=-tags=wasm2go go test -count=1 -run '^TestIssue51HardenedRuntimeHEIC$' -v .

# 实际本地 MyGo 包重新签成与现场一致的 runtime + ad-hoc。
bun run build
codesign --force --deep --sign - --options runtime build/darwin-amd64/AnyPic.app
codesign --verify --deep --strict build/darwin-amd64/AnyPic.app
go version -m build/darwin-amd64/AnyPic.app/Contents/MacOS/AnyPic
strings build/darwin-amd64/AnyPic.app/Contents/MacOS/AnyPic | rg 'github.com/tetratelabs/wazero'
# 末条预期没有匹配；转译后端应包含 github.com/gen2brain/heic.(*module).Xdecode。
```

[TestIssue51HardenedRuntimeHEIC](../../heic_runtime_issue51_darwin_test.go) 将
当前测试二进制装入临时 `.app`，执行
`codesign --force --deep --sign - --options runtime`，验证签名后启动子进程。
不增加 entitlement，并强制使用内嵌后端，避免系统 libheif 掩盖漏标签。
子进程真实运行监听服务，先放 JPEG、确认 `photo-anypic.jpg`，再放真实
HEIC、确认方向正确的 `iphone-anypic.jpg`（480×640）；随后解码 12MP 竖拍
并验证队列缩略图、缩放、预览和导出。所有设置与输入/输出在 `t.TempDir()`。

2026-12-19 修前结果是 `signal: killed`，新产生的 `.ips` 确认为
`EXC_BAD_ACCESS` / `SIGKILL (Code Signature Invalid)` / `CODESIGNING Invalid Page`，
与报告者一致；wasm2go 下子进程退出 0，整个回归 PASS（4.264 秒，无 race）。
实际 `bun run build` 包重新签名后 `--verify --deep --strict` 通过，签名为
`flags=0x10002(adhoc,runtime)`、`TeamIdentifier=not set`。崩溃/解码对照由
上述隔离的签名 `.app` 子进程执行；完整桌面 UI 和 DMG 安装尚未验收。

真实素材与来源许可在 [testdata/issue-51](../../testdata/issue-51/README.md)。
三个 `heic_*issue51_test.go` 文件覆盖解码、8 方向逐像素坐标、方向写回 1、
容器/EXIF 只旋转一次、真实 GPS 坐标字节清除、ICC 原始字节、跨格式报告、
目标预算、透明 alpha、入队/缩略图/缩放/预览/导出、美化/打码一致性、失败
重试、保护声明和序列拒绝。前端在两种语言中验证同一个 `decode_corrupt`
结果显示 HEIC 专用说明。初次接入时还检查了 UI demo 的 940×640 浅色中文、
深色英文；此次只改变构建后端，没有重新做界面主题验收。

HEIC 初次接入时，人工破坏方向、容器优先级、GPS 清洗、方向写回、ICC 保留、元数据预算、
透明后端选择和序列守卫这 8 处，每处都被相应测试的运行时断言抓住；恢复
后再跑全量验证。本次构建守卫另外人工验证三种损坏产物：一个 slice 未设
wasm2go 的 universal 包、设了标签但另行链接 wazero 的二进制、未链接 HEIC
的错误可执行文件；三种都退出 1 并命名原因。正常 universal 两个架构及
Linux/Windows 产物均通过守卫。

本次 MyGo 实际交叉构建 darwin/universal（arm64 与 amd64）、linux/amd64、
windows/amd64 均成功，产出 macOS DMG、Linux deb/tar.gz 与 Windows exe。
本机没有 NSIS，MyGo 明确跳过 Windows 安装器；Windows 只验证了可执行文件
的编译与后端标签。
跨平台构建是编译证据，Windows/Linux 原生运行未在本机验证。
