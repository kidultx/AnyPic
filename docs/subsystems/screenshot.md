# 截图链路

> 职责边界、source of truth、主要运行路径、状态转换、重要约束、验证命令 ——
> 每页六样，事实只写这一页,别处链接过来。

## 职责边界

`screenshot.go` + `decorate.go`:全局快捷键、区域截图命令选择、美化渲染
(`decorateScreenshot`,纯函数)、截图归档(`writeScreenshot`)。Windows 的
自绘框选浮层拆在三个文件:跨平台内核 `overlay.go`(选区状态机、DIP→物理
像素换算、纯黑检测,可在任意平台测试)、`overlay_windows.go`(每屏一个
窗口 + GDI 抓屏,build tag 隔离)、`overlay_other.go`(非 Windows 空实现)。
美化工作台的 IPC 入口(`PreviewDecorated`/`DecorateItem`)归
[compressor.go](../../compressor.go);页面同步归 `index.html` +
`src/main.ts`(预览模态的「对比/美化」tab)。

## Source of truth

- 快捷键与剪贴板偏好:`screenshot.go` 读 `Settings.ScreenshotShortcut` /
  `ScreenshotClipboard` / `ScreenshotPipeline`。
- 截图工具选择:`Settings.ScreenshotTool` 是闭集,`"anypic"`(默认,
  Windows 自绘浮层)或 `"system"`(系统截图工具);`normalizeSettings` 把
  缺失值与任何未知值都归一为 `"anypic"`,只有显式 `"system"` 才退出。
  其他平台忽略该设置,始终走各自的系统命令。`ScreenshotPipeline`
  （**默认 off**，只有显式 `"on"` 才开启）表示截图后自动压缩、并在压缩完成
  时用压缩结果替换剪贴板里的原图；它依赖 `ScreenshotClipboard`，后者关闭
  时 `normalizeSettings` 强制把管线也关掉，`CaptureScreenshot` 仍会再判一次，
  绝不在用户禁止复制时写剪贴板。
- 剪贴板读写全部经 `clipboard.go` 的包级函数（`clipboardReadState` /
  `clipboardReadImage` / `clipboardWriteImage` / `clipboardWriteFile` /
  `clipboardWriteTransfer` / `clipboardLeaseValid` / `clipboardWriteText` /
  `clipboardClear`），测试替换它们即可不碰真实
  剪贴板。所有权比较从不依赖容器字节：主判据是
  `clipboardPixelDigest` 对**解码后的预乘像素**求摘要（透明像素的隐藏 RGB
  差异被忽略），它跨 Windows CF_DIB / Linux 的重新编码仍成立，也能在平台
  释放回调滞后时证明当前图片仍是我们那张。写入同时经 MyGo
  `Clipboard.Write` + `ClipboardOptions.OnRelease` 返回租约 token，平台在
  剪贴板被替换、清空或 AnyPic 再次写入时使租约失效；捕获来源的复制还要求
  租约仍有效。租约不是摘要缺失时的替代品：原图无法解码就没有所有权记录，
  后续复制直接跳过。位图与文件引用的写入共用这套租约机制；文件副本的
  生命周期独立于租约释放，见[剪贴板契约](clipboard.md)。
- `CopyCaptureResult` 先要求剪贴板里仍有**图片**：空剪贴板、纯文字、文件都
  不是 AnyPic 的捕获，直接跳过。没有像素摘要也直接跳过；捕获来源（lease
  != 0）还要求租约有效；当前图像的像素摘要必须与记录相等，否则跳过——像素
  不等时即使租约仍显示有效也跳过（Windows 的释放回调可能滞后）。截图原始
  写入失败时租约 token 为 0，`rememberClipboardImage` 不记录任何所有权，
  之后绝不会覆盖剪贴板。
- 单张复制（行内「复制图片」、右键菜单、预览窗口、当前行 ⌘C / Ctrl+C）走
  `CopyItemToClipboard`：读压缩结果，未完成时读原图，优先写文件引用，
  平台写入失败才回退到 PNG 位图。`ClipboardCopy.File` 区分两种结果，
  其余字段报告实际格式、字节数、源格式、源体积与是否动图；自动截图管线
  与托盘的 `CopyOutcome.Clipboard` 也返回同一份信息，提示统一。文件路径
  保留全部帧，位图回退只进首帧并如实提示。平台映射、兼容边界与文件保留
  规则归[剪贴板契约](clipboard.md)。
- 托盘「再次复制上一张压缩结果」读 `AnyPic.lastResultID`（最近一次成功
  压缩的条目）→ `CopyLastResult` → `copyItemToClipboard`。右键菜单「复制为
  Markdown 图片」走 `CopyItemAsMarkdown`：先确保结果在磁盘上有耐久副本
  （已导出则用 `savedPath`，否则写到原图旁或输出目录），再把
  `![名称](本地路径)` 写进剪贴板；不上传任何内容。
- 美化样式:`FrameStyle`(decorate.go),六个旋钮——背景(无/纯色 hex/
  渐变预设/day-card 图案/内嵌照片)、圆角四档、描边、投影两档、边距三档、
  画布比例(只外扩不裁切)。图案 id 是闭集(patterns.go),非法值回落 `teal`;
  照片 id 是闭集(backgrounds.go 的 `photoOrder`),非法值回落 `alpine`。
  照片背景另带模糊(0–20)与压暗(0–60%)两个参数,只在该背景下生效,
  缺失字段按 0 归一化,兼容旧页面负载。照片缩略图由
  `AnyPic.PhotoBackgrounds` 从同一份内嵌 JPEG 现算 dataURL(96px),
  不单独打包图片文件。投影色随照片平均亮度自动选:亮图用暗色墨影,
  暗图用浅色雾影(`photoShadowTint`),不写死。
  **样式由页面持有,且只属于当前正在调的图**:换一张图,工作台即重置为
  默认样式、渲染缓存清空——上一张的样式与渲染结果绝不泄漏到下一张;
  不写 localStorage,不进 Settings/settings.json。后端只渲染,
  `normalizeFrameStyle` 把任何输入兜底成已定义渲染。
  `FrameStyle.Redactions` 另存当前图片的归一化矩形打码区；拖拽新增、逐个
  删除与样式调整共用撤销/重做历史。先改原图像素，再绘制装饰；工作台预览
  返回原图内容在画布里的实际位置，页面据此画框。坐标、像素与历史契约见
  [redaction.md](redaction.md)，同样不进设置或其他持久状态。
- 视觉参数(边距/圆角缩放、渐变预设表、图案表与平铺缩放、照片的 cover
  裁切/模糊/压暗、描边色、投影档位)定义在 `decorate.go` /
  `patterns.go` / `backgrounds.go`;页面侧的色板、渐变 chip、图案 chip 与
  照片 chip 列表在 `src/preview.ts`
  (`BG_SWATCHES`/`GRADIENT_PRESETS`/`PATTERN_PRESETS`/`PHOTO_PRESETS`),
  两边预设 id 与渐变 stop 对齐。

## 主要运行路径

1. 快捷键/托盘/菜单 → `screenshotRequested` → 页面 `captureScreenshot`
   → `AnyPic.CaptureScreenshot`:macOS 权限检查 → `captureRegion` 取 PNG
   → 读剪贴板/自动处理/管线偏好。`ScreenshotClipboard` 开启时原图**立刻**
   写进剪贴板并拿到所有权租约（压缩期间粘贴拿到的是原图，不是旧内容）；
   复制关闭时不写，若截图工具自己写了剪贴板则清掉。随后 `writeScreenshot`
   (Pictures/AnyPic)→ `AddPaths` → 写入成功才 `rememberClipboardImage`。
   **截图从不被隐式美化。**
2. 页面把这次加入当作 `capture` 来源：管线开启时即使 autoProcess 关闭也
   启动自动压缩；批处理结束后调用 `AnyPic.copyCaptureResult(id)`，后端
   先确认剪贴板仍有图片、捕获的租约仍有效、且解码像素与记录相等，才换成
   压缩结果；否则跳过并提示「剪贴板有新内容，已保留」。
3. 美化工作台(预览模态「美化」tab,行内 ✨ 或 tab 进入):
   每次调旋钮 → `AnyPic.previewDecorated(id, style)` 返回 dataURL 实时
   上屏(结果按样式缓存)→「应用」→ `AnyPic.decorateItem(id, style)`
   → 写 `原名-美化.png` 在原文件旁 → item 重置为 ready → autoProcess
   开启时并入自动流程。
   选中的打码区域已经写入该 PNG 的像素，后续压缩、导出和文件引用/位图复制
   都读取这份图；前端轮廓只服务于编辑，不能代替像素处理。
4. 对比 tab(status=done)保持原有压缩前后对比。

### Windows 自绘框选(默认路径)

- `captureRegion` 在 `ScreenshotTool != "system"` 且 `overlaySupported()`
  时先走 `runOverlayCapture`(两个都是测试接缝)。浮层一次 `BitBlt` 抓整个
  虚拟桌面(`SRCCOPY|CAPTUREBLT`,否则漏掉菜单、tooltip 等 layered 窗口;
  top-down 32bpp DIB,alpha 强制 255——GDI 不定义 alpha,不强制会在预乘
  管线里变透明),按 `EnumDisplayMonitors` + `GetMonitorInfoW` +
  `GetDpiForMonitor` 得到的物理矩形,每块显示器一个无边框置顶窗口,各自
  展示自己那份冻结画面;只有光标所在那一块拿键盘(拿不到也不死锁,见下)。
- **坐标系**:`PointerPosition` 返回窗口内 DIP,浮层位图是物理像素,两者
  绝不混用。换算只有一处:`physical = round(DIP × display.scale) + display.rect.Min`
  (`overlayPhysicalPoint`),选区在全局虚拟屏物理坐标里保存。抓屏位图的
  `image.Rectangle` 与虚拟屏原点相同,成功时直接 `SubImage(selection)` 裁剪,
  没有第二次偏移算术。绘制用 `physicalSize / scale` 的小数 DIP 而不是
  `Context.Size()`(整数 DIP 截断在 150% 下会留下黑边)。
- **焦点安全**:`OnBlur` 时用 `GetForegroundWindow` 判断新前台是不是我们
  自己的某个浮层——是(在多屏之间移动焦点)就忽略,不是就立即取消,对应
  `WM_ACTIVATE(WA_INACTIVE)`。另有 Esc、右键、单击不拖动、窗口被关闭、
  ctx 取消与 60 秒超时(`overlayTimeout`)六条退路;取消一律走
  `errCaptureCanceled`,静默且**不**运行系统截图工具。结束(成功或取消)
  时先 `SetForegroundWindow` 把前台还给快捷键按下前的窗口,再销毁浮层
  ——Windows 销毁前台窗口后交给 z-order 下一个,不一定是用户原来的窗口;
  失焦取消与 ctx 取消不还,用户已经选了别处。
- **成功产物**:选区裁剪后 PNG 编码,与 macOS/Linux 的 `captureRegion`
  返回值同形,后续 `writeScreenshot` → `AddPaths` → 剪贴板 → 管线完全
  相同。
- **失败与回退**:抓完先 `looksBlack`(每 4093 像素采样,99.5% 的 RGB 都
  < 8 才算黑,alpha 忽略)——RDP、DRM、独占全屏会全黑,此时回退到原有
  系统截图路径并带 `AddResult.Notice = "overlay-black"`;浮层启动/抓屏
  的其他错误记日志并回退,带 `"overlay-failed"`。页面把这两个码翻成
  本地化提示;回退抓到的图照常入队。设置改为 `"system"` 则完全不尝试
  浮层。Windows 的 GDI 抓屏改编自 kbinani/screenshot(MIT,Copyright (c)
  2016 kbinani),许可全文见仓库根目录
  [LICENSE-kbinani-screenshot.txt](../../LICENSE-kbinani-screenshot.txt)。

## 状态转换

- `captureBusy`(atomic):同一时刻只允许一次截图。
- 管线开启时,成功的截图不抢焦点:用户下一步是粘贴,不是打开队列。
  错误路径仍然前置窗口;`ScreenshotClipboard` 与 `ScreenshotPipeline` 都关
  时成功截图也会前置窗口,让队列确认截图已加入。
- 管线开关在界面上依赖「截图后复制到剪贴板」：后者关闭时前者禁用并显示
  原因；关闭复制会同时把已存的管线设置改回 off，重新打开复制不会悄悄恢复
  剪贴板替换。
- 自动流程把同时到达的多张截图并入同一批;压缩结束时只替换**最后一次**
  截图对应的剪贴板内容,更早的截图结果留在队列里。
- 美化:只对 ready/done 条目开放;压缩中(`a.running`)时
  `DecorateItem` 拒绝并删除已写出的文件;应用后条目回到 ready。

## 权限与错误(#17)

- **权限检查**:macOS 上 `CaptureScreenshot` 在运行截图命令前调用
  `CGPreflightScreenCaptureAccess`(`screenshot_permission_darwin.go`,
  purego 解析 CoreGraphics 符号,不用 cgo);没有权限时调用
  `CGRequestScreenCaptureAccess` 让系统把 AnyPic 加进权限列表并弹出
  提示,但**不运行 screencapture**。其他平台视为有权限;符号解析失败
  也按有权限处理,退回旧行为。
- **错误文本契约**:Go 与页面靠错误文本识别。`已取消截图`、`正在截图中`
  静默;`需要屏幕录制权限` 由页面弹说明并打开系统设置。Go 侧
  `errScreenCapturePermission` 与 `src/main.ts` 的
  `isScreenCapturePermission` 由 `TestIssue17PageHandlesScreenPermission`
  锁在一起。文件型 screencapture 运行失败或没产出文件仍按取消处理
  (真机未验证 Esc 的实际退出码与 stderr);权限失败已由 preflight 在截图
  前拦下。
- **出错时窗口前置**:除取消与「正在截图中」外,`CaptureScreenshot` 的
  任何错误(权限、截图工具、保存、入队)都会恢复/显示/聚焦窗口——全局
  快捷键在后台触发时,错误提示才看得见。成功路径的零点击例外不变。
- **Windows 浮层回退**:浮层失败不是错误——系统截图工具仍可能成功。两条
  回退各带一个 `AddResult.Notice`:抓屏全黑是 `"overlay-black"`(RDP、
  受保护内容),其余失败是 `"overlay-failed"`;页面按码显示本地化提示,
  并照常提示截图已加入队列。取消与超时是 `errCaptureCanceled`,既不通
  知页面也不触发回退。

## 重要约束

- 全部在本机完成(不变量 1);`decorateScreenshot` 是纯 Go 绘制,无网络;
  照片背景经 `//go:embed` 随二进制内嵌,渲染不读用户磁盘、不下载;
  Markdown 复制只写本地路径,不上传。
- 绝不覆盖原图(不变量 2):美化结果永远是 `原名-美化.png`,重名加序号。
- 绝不覆盖用户更新的剪贴板:压缩结果要求捕获租约仍有效且解码像素仍相等；
  没有像素摘要直接跳过，绝不退回租约去覆盖未知图片；空剪贴板、纯文字剪贴板
  一律不写。没有所有权记录的条目不会覆盖任何非空剪贴板；原始写入失败也不
  记录所有权。
- 跨平台回读差异是已知事实：Windows（CF_DIB）与 Linux 会返回重新编码过的
  图片，因此所有权比较从不依赖容器字节；本机只在 macOS
  验证过真实剪贴板往返，Windows/Linux 路径由单元测试模拟重编码字节守契约。
- 美化是显式动作:没有全局设置、没有截图时静默套用;样式不记忆
  (不写 localStorage),每次打开都回到默认。
- 非法样式输入由 `normalizeFrameStyle` 兜底为默认渲染,不报错。
- Windows 浮层只读取屏幕像素并画在自己窗口里,不写文件、不联网;GDI
  抓屏的第三方来源与许可见上文,不得移除归属注释与
  `LICENSE-kbinani-screenshot.txt`。浮层的坐标与焦点规则是契约:
  DIP→物理换算只允许经 `overlayPhysicalPoint`,跨屏选区只在全局物理坐标
  里表示。

## 验证命令

```sh
go test -race -run 'TestIssue17' .   # 权限检查、错误文本契约、窗口前置
go test -race -run 'TestScreenshotPipeline|TestScreenshotClipboard|TestCopy' .  # 管线、租约/像素守卫、Markdown
go test -race -run 'TestIssue1' .   # 样式归一化、各旋钮、条目应用、预览
go test -race -run 'TestPattern' .  # 图案闭集、平铺比例、边界画布、阴影色
go test -race -run 'TestPhoto' .    # 照片闭集与归一化、cover 居中、模糊/压暗、缩略图、投影色
go test -race -run 'TestOverlay|TestLooksBlack|TestNormalizeSettingsScreenshotTool' .  # 浮层坐标、纯黑检测、取消路径、回退提示
go test -race ./...                 # 全量
GOOS=windows GOARCH=amd64 go build .  # overlay_windows.go 只在交叉编译时被检查
bun run typecheck                   # tsc --noEmit
```
