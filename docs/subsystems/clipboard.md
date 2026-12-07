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
2. 在后台复制任务中准备 PNG：源 PNG 复用字节，其他静态格式修正 EXIF 方向
   后快速无损编码；JPEG 压缩 TIFF 沿用既有解码回退。不在原生 provider
   主线程上编码。Linux 的实测表明双表示破坏只接受 PNG 的网页，因此 PNG
   可用时只发布位图，不创建无用副本；PNG 超预算或不可生成时仍提供文件
   并如实提示。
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
- PNG 准备预算为 200ms 与保守的 50MiB 额外缓冲估算。内存包含解码像素、
  EXIF 旋转副本、Windows DIB/原生副本、16-bit/Adam7 和两行工作缓冲，以及
  六份编码字节和固定余量；先按尺寸检查并防溢出。时间在解码阶段之间与
  PNG 写块时检查，超出后终止后续编码，不留下后台编码 goroutine。
  这不是所有进程的实测峰值，也不包含磁盘暂存或目标应用的处理耗时。
  3840×2160 的普通 PNG 仅像素与工作缓冲估计即约 95MiB，因此在解码前
  降级为文件引用。提示必须说明部分应用可能无法粘贴图片。
- 采用数量上限，没有定时到期或后台定时清理：最新副本在后续复制、租约释放、
  重压缩和移除后继续有效，直到超过保留上限或退出；旧剪贴板历史中的第 33 个
  及更早引用可能失效。该取舍防止复用路径导致历史引用读到另一张图。
- 文件与位图写入必须共用原有租约保护，不能改用无 `OnRelease` 的便捷接口；
  截图自动替换仍必须经过 `CopyCaptureResult` 的租约及像素双重检查。
- 所有临时副本都在应用临时目录内，先落暂存文件再改名，不覆盖原图，不写
  设置以外的私有持久状态。测试使用 `t.TempDir()` 和 mock，不触碰真实剪贴板、
  用户图片、设置或网络。

## 平台实测与降级依据（2026-12-07）

使用本机合成的 1280×720 JPEG（30,386 B）与对应 PNG（247,381 B），
由抽取生产写入函数的独立 MyGo probe 发布，验证文件/位图 SHA256 与像素尺寸。
没有上传图片或发送 IM 消息。测试应用的读取顺序不能由提供方强制决定。

| 平台 / 接收方 | 同时提供文件 + PNG 的实际结果 | 当前策略 / 实测边界 |
| --- | --- | --- |
| macOS 15.4 / AppKit 剪贴板 API | `public.file-url` 与 `public.png` 均可读；NSURL 得到原 JPEG，NSImage 得到 1280×720 图片 | 双表示；系统 API 实测不能替代应用实测 |
| macOS / Chrome、微信、Finder | 原生控制初始化分别超时，未取得实际粘贴结果 | **未实测，仍需验收** |
| macOS / 飞书 | 本机未安装 | **未实测，仍需验收** |
| Windows / Chrome、微信、Explorer | 没有 Windows 真机 | **未实测**；MyGo 源码确认文件 + PNG/CF_DIB 表示 |
| Ubuntu 24.04.4 / X11 / Chrome 158.0.8127.107 默认 contenteditable | 纯文件插入 0 张；双表示插入 1 张 PNG；事件 `files` 却只暴露原 JPEG | 默认编辑区修复，但不代表所有网页均兼容 |
| 同一 Chrome / 只接受 `image/png` 的本地 paste handler | 双表示被拒绝、插入 0 张；PNG-only 接受、真实解码并插入 1 张 | **Linux 默认降级为只写 PNG**，守住旧位图行为 |
| 同一 Linux / GTK 3.24.41 `wait_for_image` | 纯文件返回 NULL；双表示与 PNG-only 均得到相同像素的 1280×720 图；双表示还可读 URI | 当前 PNG-only 能读图片；其他 GTK 应用、Wayland 未实测 |

因此评审“Linux Chrome 的 `clipboardData.files` 必然为空”的判断在此版本
不成立，实际退化发生在默认插图与 MIME 接收逻辑。PNG-only handler 的原生
`Ctrl+V` 反例符合用户指定的分平台降级条件。GitHub/Figma/Notion 的托管页面
未测试，不能从本地页面结果声称它们全部通过。

性能样本（Intel i5-8500B，非 race，3 次）：1080p JPEG 准备约 152ms，Go
分配约 10.83MiB；4K PNG 独立快速编码约 182ms，分配约 0.88MiB（不含源
像素）；实际 4K 预算拒绝路径约 10.5µs、5.2KiB，未重新解码或编码。
该测量是 Go 准备阶段的累计分配，不等于系统剪贴板峰值。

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
中的文件与 PNG、PNG-only Linux、截图替换仍可粘贴、字节/像素一致、4K、
16-bit/极宽/Adam7 内存预算和确定性时钟/输出字节上限。
其余 `TestIssue49*` 保留文件副本、失败回退、租约与保留/清理守卫；
`TestCopyCaptureResult*` 继续守截图的租约与像素检查。
平台写入可以 mock，真实接收应用的文件粘贴兼容性应在对应平台另行验收。
生成需比较两次执行后的字节，而非只看命令退出码。
