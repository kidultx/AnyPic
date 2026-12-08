# 剪贴板多表示、平台降级与租约（#49）

## 职责边界

[clipboard.go](../../clipboard.go) 管理剪贴板写入、所有权租约、截图替换守卫、
文件引用副本与 Markdown 链接。[compressor.go](../../compressor.go) 的
`copyItemToClipboard` 选择压缩结果或原图，按平台策略复制；
[clipboard_bitmap.go](../../clipboard_bitmap.go) 准备有预算的 PNG，
`Cleanup` 清理会话临时文件。[src/clipboard.ts](../../src/clipboard.ts)
统一呈现实际复制内容。压缩编码、截图取图和导出文件不由此模块负责。

## Source of truth

- `ClipboardCopy.File` 表示文件引用存在，并不排斥 PNG。
  `Format/Bytes` 描述文件或 PNG-only 的实际格式和体积；`BitmapBytes` 是同时
  提供的 PNG 大小，`BitmapOmitted` 为 `memory/time/unavailable` 时提示未附
  位图。`SourceFormat/SourceBytes/Animated` 描述源文件，所有 PNG 路径的
  动图首帧限制均须说明。`CopyOutcome.Clipboard` 交给截图自动管线和托盘
  同样的事实，不能拿源文件大小冒充 PNG 大小。
- `writeClipboardFileWithLease` 校验真实的普通文件，调用 MyGo 0.6.4 的
  `transfer.FileData`。依赖的原生后端分别写 macOS
  `NSPasteboardTypeFileURL`（`public.file-url`）、Windows `CF_HDROP` 和 Linux
  `text/uri-list`。有 PNG 时放进同一个 `transfer.Item`，不分成两个条目；
  macOS 另提供 `public.png`，Windows 另提供 PNG 与延迟 `CF_DIB`，Linux 为
  `image/png`。格式偏好由接收方决定，不添加网络访问。
- `writeClipboardImageWithLease` 与文件引用写入共用
  `writeClipboardTransferWithLease` 的 `Clipboard.Write` / `OnRelease` 租约。
  `CopyCaptureResult` 仍同时要求原始捕获租约有效、当前剪贴板有图片、解码像素
  摘要相等；文件、文字、空剪贴板及后来复制的其他图片都不得被覆盖。
- `maxClipboardFiles` 固定为 32，`AnyPic.clipboardCopies` 记录成功发布的独立
  副本目录。副本字节来自本次读到的完整压缩结果，不重新编码，也不指向可能被
  重压缩或移除操作删除的结果文件。

## 主要运行路径

1. 单张复制、托盘再次复制或经过所有权守卫的截图替换进入
   `copyItemToClipboard`，读取当前结果；未完成或保留原图的条目读取原图。
2. 在后台复制任务中准备 PNG：源 PNG 复用字节（Windows 另按延迟 DIB 像素
   预算检查画布），其他静态格式修正 EXIF 方向后快速无损编码；未旋转 JPEG
   的 8-bit YCbCr 先转成 8-bit RGBA，让 `image/png` 走快速路径；JPEG 压缩
   TIFF 沿用既有解码回退。不在原生 provider 主线程上编码。Linux 的实测
   表明双表示破坏只接受 PNG 的网页，因此 PNG 可用时只发布位图，不创建
   无用副本；PNG 超预算或不可生成时仍提供文件并如实提示。
3. 文件路径调用 `prepareClipboardFile`，在应用自己的 `session-*` 临时目录
   内创建独立 `clipboard-*` 子目录。先写 `.pending`（权限 `0600`），再重命名；
   文件完整存在后才交给系统剪贴板。macOS / Windows 有 PNG 时发布同一条目
   的文件和 PNG 替代表示，PNG 不可用时只发布文件。
4. 建立副本或文件原生写入失败时删除未发布副本，使用已经准备好的 PNG，
   不重新编码、不绕过预算重试。若连 PNG 也不可用则报错，不伪报复制成功。
   文件路径成功才返回 `File=true` 并保留副本；所有路径共用租约。
5. 每次文件引用成功发布后，只保留最新 32 个副本，超过时删除最旧目录；应用
   退出时 `Cleanup` 删除全部会话文件。启动已经取得单实例锁后，仅清理旧
   `session-*/clipboard-*` 专用目录，回收崩溃遗留副本，不扫其他结果或用户文件。

## 状态转换

- 准备中 → 写入失败：删除未发布副本，再尝试 PNG 位图。
- 准备中 → 文件引用发布成功：加入保留列表，随后按 32 个的上限清理最旧副本。
- 租约有效 → 剪贴板被替换、清空、刷新或关闭：`OnRelease` 使 token 失效，
  保留列表中的文件仍存在；租约释放不是文件删除信号。
- 条目移除、重压缩或队列清空：不删除已经发布的独立剪贴板副本。
- 退出：先关闭复制入口，再删除整个会话目录并清空副本列表。退出回调不等待
  正在请求原生 UI 线程的复制写入，避免互相等待；退出期间未完成的复制不报告
  成功，也不能重新创建会话目录。崩溃留下的专用副本在下次启动清理。

## 重要约束

- 文件引用本身只有本机路径。接收方支持文件粘贴时读取完全相同的文件字节；
  原生写入成功不证明目标应用接受格式。默认提供位图兼容图片接收方；对有
  实测反例的平台降级为 PNG-only，不能用文件写入成功声称图片已经可粘贴。
- PNG 准备保留 **200ms** 时间熔断与 **50MiB** 缓冲估算，按以下阶段分别
  检查，不能将已经结束的源解码和后续 Windows DIB 工作相加：
  - 源文件已经是 PNG：直接复用同一字节缓冲，估算原字节、不可变 transfer
    快照及原生 payload 共三份；不分配解码像素、旋转副本、Adam7 或滤波行。
    **macOS/Linux** 只交付字节、进程不解码，尺寸本身不触发降级。**Windows**
    的延迟 CF_DIB provider 会在接收方粘贴时于 AnyPic 进程内解码该 PNG 并
    分配 DIB，因此复用路径同样按下面的 DIB 像素模型检查画布：一张字节很小
    但描述超大画布（如 12000×12000）的 PNG 会在写入剪贴板前降级为
    `memory`，而不是等到粘贴时卡死消息循环。
  - 需要转 PNG：先按源尺寸检查解码像素（4/8 B/px）、可能的 4 B/px EXIF
    副本、1MiB 编码器工作区、六行最大 8 B/px 的滤波缓冲和两份编码输出容量。
    同时保留源文件字节一次。发布阶段则估算源字节与三份 PNG 缓冲，取两个
    阶段各自允许的 PNG 上限，而非乘六或叠加阶段峰值。
  - 未旋转 JPEG 解码得到 `*image.YCbCr`，编码前转成 8-bit `*image.RGBA`：
    这是与 `image.YCbCr.At` 相同的 `color.YCbCrToRGB` 色彩空间转换，不重
    采样色度、不做有损量化，像素与 16-bit PNG 路径只在 8-bit 舍入范围内
    一致。转换后 `image/png` 走 8-bit 快速路径，编码体积与耗时明显下降，
    Windows 预算从 12 B/px 回到 8 B/px；JPEG 本身只有 8-bit，不存在被丢弃
    的精度。16-bit 源仍按 16-bit 输出计 12 B/px。
  - **只有 Windows 转码/复用路径**额外估算 DIB 阶段。MyGo provider 先完成
    `PNG 解码 + Go DIB`，返回的只有 DIB；之后才是 `Go DIB + native copy`。
    像素工作量为 `max(PNG 解码 B/px + 4, 8)`，8-bit PNG 为 8 B/px，16-bit
    为 12 B/px，另计两份 40 B DIB 头。使用实际修正方向/归一化后的颜色模型。
    macOS/Linux 不为 Windows DIB 计费。
  时间在配置/解码/归一化阶段之间与 PNG 写块时检查，超过 200ms 后终止后续
  编码并返回 `time`，不留下后台编码 goroutine。提示分别说明 `200ms` 时间
  或 `50MiB` 内存原因，并说明未附位图、部分应用可能无法粘贴图片。
- 上述内存数字是准备工作与保留缓冲的**估算，不是进程 RSS/系统剪贴板峰值
  的硬上限**。MyGo 瞬态副本、等待 GC 的图像、系统/目标应用的后续处理、磁盘
  暂存均不由它保证；Windows 复用 PNG 的延迟 CF_DIB 解码与转换已计入像素
  预算，但它发生在接收方粘贴时，不受准备阶段 200ms 保证。完整复制动作
  不保证在 200ms 内结束，单次解码/编码写块在返回控制后才能被检查。
- 采用数量上限，没有定时到期或后台定时清理：最新副本在后续复制、租约释放、
  重压缩和移除后继续有效，直到超过保留上限或退出；旧剪贴板历史中的第 33 个
  及更早引用可能失效。该取舍防止复用路径导致历史引用读到另一张图。
- 文件与位图写入必须共用原有租约保护，不能改用无 `OnRelease` 的便捷接口；
  截图自动替换仍必须经过 `CopyCaptureResult` 的租约及像素双重检查。
- 所有临时副本都在应用临时目录内，先落暂存文件再改名，不覆盖原图，不写
  设置以外的私有持久状态。测试使用 `t.TempDir()` 和 mock，不触碰真实剪贴板、
  用户图片、设置或网络。

## 已知仍会降级的场景（2026-12-08）

- **Retina / 4K JPEG / WebP**：预解码像素按 8 B/px 计，3024×1964（47.5MiB）
  只剩约 1.5–2MiB 输出余量，3456×2234 与 3840×2160 的像素成本本身已超过
  50MiB。把 Retina/4K 截图压成 JPEG/WebP 后复制仍会按 `memory` 只提供文件
  引用；只有 PNG 复用支持这些尺寸（Windows 还受下一段的 DIB 预算限制）。
  压缩文件本身的分辨率与字节不受影响。
- **Windows 复用的 PNG**：延迟 CF_DIB 按 8 B/px（8-bit）或 12 B/px（16-bit）
  计入。12000×12000 这类小字节超大画布、4K（3840×2160，约 63MiB）紧凑 PNG、
  以及编码字节超过 DIB 余量的 16-bit PNG 会降级为 `memory`；3,000,000×1
  这类像素不多的极宽复用 PNG 不分配滤波行，仍可提供。macOS/Linux 不受此
  限制，但真实持有的编码字节仍需 ≤ 16.67MiB。
- **Linux 超预算**：仍只写 PNG；`memory`/`time` 时回退到 `text/uri-list`
  文件引用。按既有 Chrome 实测，只接受 `image/png` 的网页可能插入 0 张图；
  提示会说明未附位图。
- **动图**：所有剪贴板位图路径只提供首帧 PNG；文件引用保留全部帧。
- **时间**：200ms 是准备阶段的熔断值，不保证完整复制或原生写入；单次
  解码/编码写块返回控制后才检查，Windows 延迟 CF_DIB 发生在接收方粘贴时。

## 平台实测与降级依据（2026-12-07）

使用本机合成的 1280×720 JPEG（30,386 B）与对应 PNG（247,381 B），
由抽取生产写入函数的独立 MyGo probe 发布，验证文件/位图 SHA256 与像素尺寸。
没有上传图片或发送 IM 消息。测试应用的读取顺序不能由提供方强制决定。

| 平台 / 接收方 | 同时提供文件 + PNG 的实际结果 | 当前策略 / 实测边界 |
| --- | --- | --- |
| macOS 15.4 / AppKit 剪贴板 API | `public.file-url` 与 `public.png` 均可读；NSURL 得到原 JPEG，NSImage 得到 1280×720 图片 | 双表示；系统 API 实测不能替代应用实测 |
| macOS / Chrome、微信、飞书、Finder | 前一轮未取得应用粘贴结果，本次预算修正没有重新操作应用 | **未实测，由用户真机验收** |
| Windows / Chrome、微信、Explorer | 没有 Windows 真机 | **未实测**；MyGo 源码确认文件 + PNG/CF_DIB 表示 |
| Ubuntu 24.04.4 / X11 / Chrome 158.0.8127.107 默认 contenteditable | 纯文件插入 0 张；双表示插入 1 张 PNG；事件 `files` 却只暴露原 JPEG | 默认编辑区修复，但不代表所有网页均兼容 |
| 同一 Chrome / 只接受 `image/png` 的本地 paste handler | 双表示被拒绝、插入 0 张；PNG-only 接受、真实解码并插入 1 张 | **Linux 默认降级为只写 PNG**，守住旧位图行为 |
| 同一 Linux / GTK 3.24.41 `wait_for_image` | 纯文件返回 NULL；双表示与 PNG-only 均得到相同像素的 1280×720 图；双表示还可读 URI | 当前 PNG-only 能读图片；其他 GTK 应用、Wayland 未实测 |

因此评审“Linux Chrome 的 `clipboardData.files` 必然为空”的判断在此版本
不成立，实际退化发生在默认插图与 MIME 接收逻辑。PNG-only handler 的原生
`Ctrl+V` 反例符合用户指定的分平台降级条件。GitHub/Figma/Notion 的托管页面
未测试，不能从本地页面结果声称它们全部通过。

上述 AppKit / Linux 接收结果来自前一轮，追加预算修正没有复跑原生应用。
`BenchmarkIssue49ClipboardBitmap` 测 1080p/1440p 平滑 JPEG、Retina/4K PNG
复用和实际编码字节超预算的 4K PNG；`BenchmarkIssue49MediumEntropyClipboardBitmap`
另测中等熵 2K JPEG。两者都报告 `time_omit/op`、`memory_omit/op`、实际 PNG
字节及 Go 累计分配。`*MemoryOnly` 冻结时钟以测完整编码，不代表生产 200ms
已通过；真实截止版本必须单独查看。源 fixture 分配不在 `B/op` 内，累计分配
不等于峰值内存。PNG 复用数字来自 macOS；Windows 复用路径按 DIB 像素预算
检查，4K 紧凑 PNG 在 Windows 上会降级。

本轮 Intel i5-8500B / macOS 15.4.1，非 race，`-benchtime=3x -count=3`
（各场景 9 次）的本机合成样本均值：

| 准备场景 | 时间 | Go 累计分配 / 次 | 实际结果 |
| --- | ---: | ---: | --- |
| 2560×1440 平滑 JPEG，真实 200ms 截止 | 87.2ms | 21,832,941 B | 9/9 提供 175,282 B 8-bit PNG |
| 2560×1440 中等熵 JPEG（文字+色块+噪声），真实 200ms 截止 | 174.0ms | 26,418,144 B | 9/9 提供 1,526,060 B PNG |
| 3024×1964 PNG 复用 | 5.56µs | 5,280 B | 9/9 提供原 148,617 B PNG |
| 3840×2160 紧凑 PNG 复用（macOS） | 4.0µs | 5,280 B | 9/9 提供原 195,871 B PNG；Windows 同图按 DIB 预算降级 |
| 3840×2160 高熵 PNG | 5.4µs | 5,280 B | 9/9 `memory`；24,896,433 B × 3 ≈ 71.23MiB |

8-bit 转换前同一平滑样本为 194.64ms / 247,503 B；转换后 87.2ms / 175,282 B。
中等熵样本在旧 16-bit 路径上仅编码就需约 312ms（超过 200ms），转换后完整
准备 174.0ms，仍接近 200ms 上限；其他内容或机器仍可能按 `time` 降级。
这只测已经读入字节后的 Go 准备阶段，未测原生写入和接收应用。

## 验证命令

```sh
go test -race -run 'TestIssue49|TestCopy|TestScreenshotPipeline|TestScreenshotClipboard' .
go vet ./...
go test -race -count=1 -timeout 25m ./...
bun run typecheck
bun test
bun run generate
bun run generate
```

`clipboard_multiformat_issue49_test.go` 在原生边界捕获真实 offer，守一个条目
中的文件与 PNG、PNG-only Linux、截图替换仍可粘贴、字节/像素一致、实际
超预算 4K 文件降级及失败清理、16-bit/极宽转码与 PNG 复用不分配 Adam7 缓冲；
Windows 复用 PNG 另守 12000×12000 超大画布、4K 紧凑 PNG 与 16-bit 1900×1800
的 DIB 降级，以及 3,000,000×1 不误杀。
`clipboard_bitmap_budget_issue49_test.go` 以受控时钟证明 2560×1440 平滑 JPEG、
3024×1964 PNG 能通过三个平台模型并产生位图；另守 YCbCr→8-bit RGBA 的逐像素
等价、8-bit PNG 输出、旧 16-bit 编码在体积和真实耗时上被超越、三份 PNG 缓冲
内存边界、只有 Windows 计 DIB、200ms/200ms+1ns 和编码写块上限。
`clipboard_bitmap_medium_issue49_test.go` 用文字+色块+噪声的中等熵 fixture
证明 2K JPEG/WebP 通过三个平台模型、真实时钟下转换路径快于 16-bit 编码、
Retina JPEG 3024×1964 与 Retina WebP 3456×2234 仍按 `memory` 降级。
`clipboard_tiff_issue49_test.go` 守标准配置读取失败后的 JPEG-TIFF 回退、
配置探测不读取 JPEG payload、超尺寸在分配画布前被拒绝及损坏输入不伪成功。
其余 `TestIssue49*` 保留文件副本、失败回退、租约与保留/清理守卫；
`TestCopyCaptureResult*` 继续守截图的租约与像素检查。
平台写入可以 mock，真实接收应用的文件粘贴兼容性应在对应平台另行验收。
生成需比较两次执行后的字节，而非只看命令退出码。
