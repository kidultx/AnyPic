# AnyPic · 轻一点，依然惊艳

中文 · [English](README.en.md)

AnyPic 是一款使用 [MyGo](https://github.com/egoist/mygo) 构建的跨平台图片压缩桌面应用。界面取法简洁的桌面工具：中性画布上排布白色细边卡片，灰色药丸式控件、白色滑块的分段开关、发丝级分隔线与克制的靛蓝主色，设置收在侧栏，操作贴近内容。所有图片都只在本机处理。

官网与 40 秒介绍视频：<https://kidultx.github.io/AnyPic/>

![AnyPic 界面](docs/screenshot.png)

## 下载

| 平台 | 安装包 |
| --- | --- |
| macOS（Intel / Apple Silicon 通用） | `AnyPic <版本>.dmg` |
| Windows 10/11 | `AnyPic Setup <版本> amd64.exe` |
| Linux | `anypic_<版本>_amd64.deb` 或 `anypic-<版本>-linux-amd64.tar.gz` |

到 [Releases](../../releases) 页面下载对应平台的安装包。安装包由 GitHub Actions 在每次发布 tag 时自动构建（见下文「发布」）。装好之后，「关于 AnyPic → 检查更新」可以在应用内检查新版本并下载安装：Windows 和 macOS 会先确认并退出 AnyPic 再打开安装包，Linux 则定位到下载的文件。

> macOS：安装包未经过 Apple 公证，首次打开如果被 Gatekeeper 拦截，请在「系统设置 → 隐私与安全性」里点「仍要打开」。Linux 运行需要系统 WebKitGTK（`libwebkit2gtk-4.1`），Windows 需要 WebView2（Windows 10/11 通常已预装）。

## 功能

- **批量处理**：拖入文件、整个文件夹，或使用系统选择器一次添加最多 500 张图片。超出单批上限的图片会作为一条汇总提示报出数量，不会静默截断；文件夹里认得出是图片但暂不支持的格式（AVIF、PSD、RAW 等）也会如实计入跳过提示，`.DS_Store`、视频、文本等普通文件则不会制造噪音。
- **打开方式**：AnyPic 注册为图片的打开方式之一——在 Finder / 资源管理器里用「打开方式」选 AnyPic、把图拖到 Dock / 任务栏图标，或命令行传入，都会直接加入队列（Windows / Linux 上后续启动会把文件交给已运行的实例）。
- **队列批量操作**：勾选多张或全选后一键移除所选（可撤销），并可按文件名过滤队列。队列也像真正的列表一样工作：↑/↓ 移动、Shift+↑/↓ 或 Shift+点击连选、⌘/Ctrl+A 全选可见项、⌘/Ctrl+C 复制当前行的压缩结果、Delete/Backspace 移除所选（⌘⌫ 仍是清空队列），空格或回车打开预览；右键任意一行可预览、复制图片、美化、导出、在文件夹中显示或移除——列表与网格两种视图一致。
- **复制压缩结果**：行内「复制图片」按钮、右键菜单、预览窗口，或对着一行按 ⌘C / Ctrl+C，macOS / Windows 同时提供压缩文件引用与 PNG 位图，让接收应用选择。文件引用保留 JPEG / WebP / PNG 的原始字节、体积及动图全部帧；位图供网页与图片编辑器粘贴，提示分别报告文件和 PNG 的实际体积。Linux 为保住只接受 PNG 的网页粘贴行为，默认只写 PNG 位图；文件引用写入失败时也回退 PNG。所有位图路径的动图只复制首帧，提示会说明。PNG 准备实际超过 200ms 或按平台估算的缓冲超过 50MiB 时，只写文件引用，提示具体时间或内存原因、未附位图及部分应用可能无法粘贴图片；现有 PNG 复用在 macOS / Linux 只计字节缓冲，不因 Retina/4K 尺寸本身降级，Windows 因延迟提供 CF_DIB 会在本进程内解码，超大画布仍按像素预算检查。平台预算边界、实测、读取优先级及临时文件保留见[剪贴板契约](docs/subsystems/clipboard.md)。
- **粘贴入队**：在其他应用复制图片后，按 ⌘V / Ctrl+V 直接加入队列；粘贴的图片存到「图片/AnyPic」，与截图同级。
- **快捷键截图**：默认 ⌘⌥S（Windows / Linux 为 Ctrl+Alt+S），在「偏好设置」（⌘,，或侧栏底部）里点击快捷键后可直接录制新的组合键；随时框选屏幕区域，截图自动存到「图片/AnyPic」并加入队列，还可选择是否同时复制到剪贴板。macOS 上通过临时文件取图，不读取剪贴板，因此不会反复弹出粘贴权限提示。Windows 上框选由 AnyPic 自己的浮层完成：每块显示器一个置顶窗口，展示按下快捷键那一刻的冻结画面（GDI 抓屏，全程本机）；Esc、右键、单击、失去前台或 60 秒无操作都会取消，结束后焦点交还按下快捷键前的窗口（失焦取消除外）。「偏好设置 → 截图」里的「截图后自动压缩并复制」默认关闭；开启后截图先复制原图，压缩完成时自动换成压缩结果，期间粘贴拿到的是原图。只有剪贴板仍是 AnyPic 放入的那张图时才会替换——压缩期间复制了文字、图片或清空了剪贴板，都会保留用户的新内容。该开关依赖「截图后复制到剪贴板」，后者关闭时它也会关闭。托盘菜单也提供「再次复制上一张压缩结果」。
- **预览内美化**：预览界面里有「对比 / 美化」两个页签，美化工作台提供背景（纯色 / 渐变预设 / 15 种 day-card 图案与自定义取色 / 4 张可调模糊与压暗的照片）、圆角、细描边、投影、边距与画布比例（1:1 / 4:3 / 16:9，只外扩不裁切）六组旋钮，调整实时反映在大图上，满意后一键应用——生成 `原名-美化.png` 旁存于原图旁，原图不动，随后照常压缩导出。「打码」工具可拖拽多个矩形做马赛克、逐个删除，并支持撤销/重做；先打码原图内容，再叠加装饰，应用后的导出与复制都包含真实打码像素，详见[打码契约](docs/subsystems/redaction.md)。美化完全在本机生成，图案背景是纯代码绘制，照片背景随应用内嵌，都不联网取素材。
- **托盘常驻**：关闭窗口后 AnyPic 留在菜单栏 / 通知区域，截图快捷键继续可用；可在「偏好设置」里选择关闭窗口后是否隐藏 Dock 图标（默认隐藏），从菜单栏图标可重新打开窗口或退出。AnyPic 同一时间只运行一份：它已在运行时再次启动，会把已有的窗口带回前面，不会开出第二份。
- **开机启动**：可在「偏好设置」里开关「开机时启动 AnyPic」，写入系统的登录项（macOS 登录项 / Linux XDG autostart / Windows 注册表 Run），开关状态与系统实际状态保持同步。
- **智能压缩**：JPG/PNG/WebP 保持原格式；GIF/BMP/TIFF 与 HEIC/HEIF 自动转为更通用的 JPG（不透明）或 PNG（透明）。iPhone 默认拍摄的 HEIC 照片可直接加入队列，在本机解码并校正竖拍方向，不需要另装解码器；目标体积、缩放、美化和打码沿用同一流程，也可按设置转为 WebP。HEIC/HEIF 只作为输入，透明图片不会被悄悄压成黑底或白底。解码路径、批量性能及变体限制见 [HEIC 说明](docs/subsystems/heic.md)。
- **动图转 WebP**：动画 GIF / WebP 转成动画 WebP，帧数、节奏、循环与透明都保留，绝不只留第一帧；转码反而更大就保留原图并标注「未压小」——只说明这次没有压小，不谎称原图已是最优。APNG（动图 PNG）暂不改写，保留原图并在行内标注「APNG 保留原图」，同样绝不只留第一帧；动图识别按文件内容而不是扩展名，改了后缀的动图也不会被骗过去。美化（描边/背景等）暂不支持动图。
- **三种输出**：自动 / JPG / PNG / WebP，质量滑杆覆盖 30–100；选 JPG 时，带透明的图片改存 PNG，不铺白底。
- **按需缩放**：可把长边限制到 3840、2560、1920、1600、1280 或 800 像素，使用 Lanczos 重采样；预设中也可填写其他长边值（至少 320 像素）。
- **目标体积**：可按每张 500 KB / 1 MB / 2 MB 或自定义上限压缩。JPG/WebP 与动图（转成动画 WebP）都会搜索能放进上限的最高质量；连最低质量也放不下时如实标注「未达目标 · 最小 58 KB · 质量 10」，把实际体积和实际质量一起给出，并保留能压出的最小结果，不会悄悄放弃。PNG 是无损格式，无法按上限调质量，选择器旁会明确提示；结果仍可能超出。透明图片在目标模式下也保持 PNG 无损，同样可能超出。
- **场景预设与参数记忆**：工具栏一键切换「发文档 / 发社媒 / 原图无损」，可编辑、删除，或将当前格式、质量、尺寸、目标体积与文件名后缀另存为预设。重启恢复最后手动参数或上次选中的预设；切换预设只影响之后加入的图片，已有队列和运行中的任务保留参数。保存目录、主题、语言与截图设置独立保留，详见[预设契约](docs/subsystems/presets.md)。
- **监听文件夹自动压缩**：在「偏好设置 → 监听文件夹」选择目录并开启，新增或修改的图片稳定后自动按到达时的参数压缩并保存；可选递归（最多 8 层）和独立输出目录，留在托盘也继续工作。每 1.5 秒轮询，启动时已有文件不补压；不跟随子项符号链接，跳过自己的输出，重名加序号、原图不覆盖。队列满 500 项会提示等待数量，移除条目后自动重试；目录错误会关闭监听并显示原因。策略与限制见[监听契约](docs/subsystems/watch-folder.md)。
- **不牺牲清晰度的诚实处理**：如果重新编码没有更小，会直接使用原图并标注「未压小」——只说明本次没能压小，不谎称原图已是最优；目标体积模式下原图本就达标时标「已在目标内」。无损 PNG 输出前还会逐像素校验，像素有任何变化就退回原图并说明。队列还会按实测 SSIM 标出「几乎无差别 / 轻微损失 / 明显损失」，并在悬停时显示具体分数——判断依据是压缩后的实际画质，不是设置里的质量数字。动图不测 SSIM，会明确显示「画质未测量」，不会把未测量混成 0 分。超过 1600 万像素且内容不易压缩的 PNG 会采用快速编码以控制耗时，行内标注「大图快速模式」，说明体积可能不是最小；容易压缩的大图（UI 截图、纯色/渐变背景等）仍会走完整搜索，拿到应有的压缩收益。
- **色彩与元数据**：重新编码时保留源文件的 ICC 色彩配置（PNG 的 iCCP、JPEG 的 APP2 段原样拷贝；HEIC/HEIF 主图的 ICC 原始字节封装进 JPG 或 PNG，不做额外色彩转换），P3 图片不会因为丢了 profile 而偏色。只有 ICC 声明的色彩空间与输出像素一致时才会透传：CMYK profile 配上 3 通道输出、灰度图带 RGB profile 这类矛盾组合会丢弃 profile 并在行内如实标注「不兼容的 … ICC 已移除」，绝不把错误的 profile 写进文件。CMYK 源图没有本机色彩转换引擎，直接保留原图并标注，颜色不被猜着改。WebP 输出目前不写 ICC，会在行内标注「ICC 未写入（WebP）」，不再无声消失。JPEG 与 HEIC/HEIF 的 EXIF 在 JPG 输出时选择性保留：GPS 位置信息被移除，拍摄时间、机型等字段保留，方向标记按已旋转或翻转的像素校正为 1；HEIF 容器变换优先，避免与 EXIF 重复旋转。HEIC 转 PNG/WebP 时不携带 EXIF，会标注移除；源图有 GPS 时也如实报告其移除。队列行会写明「ICC · GPS 已移除」；跨格式转换带不走、残缺或无法解析的元数据同样如实标注。
- **失败可重试**：处理失败的图片可一键重试，已完成的不再重新编码。
- **前后对比**：在应用内拖动分割线查看压缩前后的细节差异；滚轮或触控板缩放、拖动平移（原图与压缩后同步），「适应窗口 / 100%」一键切换并显示当前比例，←/→ 切换上一张 / 下一张。
- **灵活的保存方式**：保存到原图旁边或指定文件夹，支持自定义文件名后缀与批量导出。
- **中英双语**：界面默认跟随系统语言（没有中文时用英文），可在「偏好设置 → 外观 → 语言」固定为中文或 English；侧栏、菜单、对话框、错误提示与 aria 标签一并切换。文案集中在本机目录 `locales/`，新增语言不需要改界面代码。
- **简洁的桌面界面**：中性底色、白色细边卡片与清晰的表格，支持可隐藏式标题栏、原生菜单、快捷键、拖放、亮/暗主题和窗口状态记忆。
- **隐私优先**：不上传图片、没有账户、没有遥测，图片处理完全在本机完成；拖入 SMB/NFS 等网络挂载上的文件夹时，读取这些文件会经过网络——那是你选择的输入位置，不是应用上传图片。应用唯一的联网行为是检查更新与下载安装包（仅在你操作时，只访问 GitHub Releases）。退出应用时会清理临时文件；如果队列里还有已压缩但未导出的图片，退出前会先问一句，可以「先导出」或「直接退出」，也可以留下继续用。

## 技术栈

| 层次 | 实现 |
| --- | --- |
| 桌面框架 | MyGo 0.6.4（Go + 系统 WebView，Typed IPC） |
| 前端 | 原生 TypeScript + Vite，无 UI 框架依赖 |
| 解码 / 缩放 | `disintegration/imaging`、Go 标准库 |
| JPEG / PNG | Go 标准库；PNG 另用自写 filter 搜索 |
| WebP | `gen2brain/webp`（纯 Go，内嵌 libwebp） |
| BMP / TIFF | `golang.org/x/image` |
| HEIC / HEIF | `gen2brain/heic`（purego 加载 libheif / wasm2go 转译的纯 Go）；透明辅助层用 `gen2brain/h265`（纯 Go） |

MyGo 负责窗口、菜单、文件对话框、文件拖放与 Go ↔ TypeScript 事件桥接；`compressor.go` 中的 `AnyPic` 服务负责队列、压缩、缩略图、预览与导出。

## 开发

需要 **Go 1.27.3+** 和 **Bun**：

```bash
bun install
bun run dev          # 启动 MyGo 桌面开发环境
```

只预览前端（浏览器中会进入带演示数据的 demo 模式）：

```bash
bun run dev:web
```

## 验证与打包

```bash
bun run typecheck    # TypeScript 类型检查
bun run test         # Outcome 前端值语义与展示测试
GOFLAGS=-tags=wasm2go go vet ./...
GOFLAGS=-tags=wasm2go go test -race -count=1 -timeout 25m ./...  # 后端单元与集成测试（含压缩基准集对比）
bun run build        # 生成 build/ 下的应用包与安装包
```

`bun run dev` / `bun run build` 与 CI 三平台构建统一设置
`GOFLAGS=-tags=wasm2go`，HEIC 的内嵌后端在编译期转成 Go，避免 macOS
hardened runtime 因 wazero 的 JIT 可执行页杀死应用。签名策略和 entitlement
保持原有配置。构建标记透传、签名回归与性能实测见 [HEIC 说明](docs/subsystems/heic.md)。

压缩器带一组固定的基准图（`testdata/benchmark/`，19 个用例、`du` 832 KB：两张截图（含应用真实截图）、三张照片（含两张 NASA JPL 公版地球照片）、两张透明 PNG（含项目 logo）和两段动画（含真实截图派生的动画）），`TestBenchmarkSet` 会记录每个输出格式的体积、SSIM 与动画的未测量标记，并对照 `baseline.json` 拦截超过 2% 的体积回退或 0.002 的画质回退。画质三档的阈值（0.98 / 0.92）按这组数据在质量 82 下的分布校准：真实截图与 logo 为 0.999–0.991，真实照片 0.994–0.987，合成照片与目标体积结果为 0.933–0.942。改动编码参数后用 `go test -run TestBenchmarkSet -v .` 查看对比表；有意改变取舍时用 `-update-benchmark` 重录基线，并在提交里说明原因。

`bun run build` 会自动解锁本地签名钥匙串（`~/Library/Keychains/anypic-signing.keychain-db`，密码 `anypic-local`），并使用其中的自签名证书「AnyPic Local Signing」签名；证书身份固定，因此 macOS 的屏幕录制授权在重新打包后依然有效。CI 构建不再一律使用 ad-hoc：发布构建用固定的发布证书签名（见下文「发布与 CI」），只有没配 secret 的冒烟构建或手动分支构建才退回 ad-hoc。

跨平台打包（MyGo 不依赖 cgo，可在 macOS 上交叉构建）：

```bash
GOFLAGS=-tags=wasm2go bunx mygo build -platform darwin/universal,linux/amd64,windows/amd64
```

> Linux 运行需要系统 WebKitGTK，Windows 需要 WebView2（Windows 10/11 通常已预装）；MyGo 本身不依赖 cgo。

## 发布与 CI

仓库带三个 GitHub Actions 工作流：

- **`.github/workflows/ci.yml`**：push 到 `main` 或每个 pull request 时，跑 `tsc`、`go vet`、`go test -race` 并做一次 darwin/amd64 构建冒烟。
- **`.github/workflows/release.yml`**：推送 `v*` tag（或在 Actions 页手动触发）时，在三个矩阵系统上分别构建 `darwin/universal`、`linux/amd64`、`windows/amd64`，上传构建产物为 artifact；tag 构建还会汇总所有产物创建一个 GitHub Release（草稿，自动生成发布说明），确认后发布即可。
- **`.github/workflows/pages.yml`**：`site/` 有改动并 push 到 `main` 时（或在 Actions 页手动触发），把 `site/` 原样发布到 GitHub Pages（<https://kidultx.github.io/AnyPic/>）。官网没有构建步骤；改介绍视频时改 `site/video/src/index.html` 的分镜，再按 `site/video/render.mjs` 开头的说明重新生成。

CI 与 Release 的 Go 检查和构建都使用 `wasm2go`；构建后检查二进制的标签和
链接依赖，macOS universal 的两种架构分别检查，遗漏标签或链接 wazero 就失败。

发一个新版本的流程：

```bash
# 1. 更新 mygo.config.ts 里的 version
# 2. 提交并打 tag
git tag v0.1.1
git push origin main v0.1.1
# 3. 等 Actions 跑完，在 Releases 里把草稿发布
```

macOS 发布包用一张固定不变的自签名证书「AnyPic Release Signing」签名，designated requirement 因而跨版本保持为 `com.anypic.desktop` 加证书哈希，升级后屏幕录制授权不再丢失。证书放在两个仓库 secret 里：`MACOS_SIGNING_P12`（p12 的 base64）和 `MACOS_SIGNING_PASSWORD`；`.github/workflows/release.yml` 在 macOS job 构建前把它们导入临时钥匙串，构建后用 `.github/scripts/macos-verify-release.sh` 校验 `.app` 与 DMG 的签名。仓库里的 `.github/macos-signing-cert.pem` 是公钥证书，也是期望的签名身份，CI 会确认导入的证书与它一致。tag 构建缺少这两个 secret 会直接失败，绝不会悄悄发出 ad-hoc 包；手动 `workflow_dispatch` 缺 secret 时会退回 ad-hoc 并打一条 warning。换证书会让 designated requirement 改变，所有 Mac 用户都要重新授权一次屏幕录制，属于破坏性变更。如需公证分发，给仓库配置 Apple Developer 证书与 `macos.notarize` 即可。

界面按一套扁平的设计 token 组织（界面语言参考 [magpie](https://github.com/yetone/magpie)），并使用 [Hallmark](https://github.com/Nutlope/hallmark) 的 app-scope 规则做过静态审计，检查颜色 token、对比度、焦点与禁用态、溢出和 ARIA。Hallmark 只参与设计检查，不进入构建产物。

## 支持格式与限制

- 可输入：JPG/JPEG、PNG（含 APNG）、WebP、GIF（含动画）、BMP、TIFF/TIF、HEIC/HEIF（HEVC 静态主图）。
- 可输出：JPG、PNG、WebP（选 JPG 时，带透明的图片改存 PNG，不铺白底）；动画 GIF / WebP 输出为动画 WebP；APNG 与 CMYK 源图保留原图并说明原因。
- 单文件上限 250 MB，单批最多 500 张；超出数量会汇总提示。
- 暂不支持 AVIF；文件夹中拖到它时会计入跳过提示。HEIC/HEIF 解码失败会保留错误行，明确提示「HEIC/HEIF 解码失败」并可重试；加密文件、图像序列及非 HEVC 的 HEIF 变体等限制见 [HEIC 说明](docs/subsystems/heic.md)。
- PNG 输出为无损重编码，编码器会在逐像素校验内尝试多种 filter 取最小结果（超过 1600 万像素或非 8-bit RGB 图沿用标准库档位）；质量滑杆不生效是 PNG 格式本身的限制。
- 重新编码保留兼容的 ICC 色彩配置；JPG 输出保留 JPEG/HEIC 的 EXIF，移除 GPS 并把方向校正为 1，其余字段保留。HEIC 的 EXIF 在 PNG/WebP 输出中移除并标注；XMP、IPTC、注释等其它元数据不保留。跨格式转换无法携带的元数据会在结果行如实标注。
- Windows 截图默认用 AnyPic 自己的浮层；抓屏全黑（远程桌面、受保护内容、独占全屏）或浮层启动失败时，会如实提示并回退到系统截图工具（Snipping Tool）。「偏好设置 → 截图」的「使用系统截图工具」开关可以始终走系统工具。
- macOS 上截图前，AnyPic 会检查「屏幕与系统录音」（旧系统叫「屏幕录制」）权限；没有权限时不会去截图，而是提示你去「系统设置 → 隐私与安全性 → 屏幕与系统录音」允许 AnyPic（如果 AnyPic 的开关已经打开，却还是出现这个提示，先选中它点「−」删掉，再重新允许；允许后退出并重新打开 AnyPic）。「偏好设置 → 截图」里的「无法截图？检查屏幕录制权限」可直接打开该设置。正式版安装包用固定的自签名证书签名，升级后这项权限会保留；从 0.1.7 及更早的版本升级时，需要按提示重新允许一次。从源码构建时请参考上文「验证与打包」配置固定的签名身份，否则每次重新打包都要重新授权；对外分发时改用 Developer ID 证书并公证。Linux 需要 gnome-screenshot、spectacle 或 grim + slurp + wl-copy 之一。

## 项目结构

```text
main.go            应用入口、窗口、原生菜单、托盘与命令事件
compressor.go      图片队列、压缩管线、预览、导出、设置持久化
watch_folder.go    文件夹轮询、稳定性去重、参数快照、自动保存与监听生命周期
outcome.go         一次压缩的不可变结果、稳定原因与 IPC 快照
quality.go         目标体积质量搜索与 SSIM 画质测量
metadata.go        色彩配置兼容性检查与透传、EXIF 选择性保留与无损 PNG 逐像素校验
heic.go            HEIC/HEIF 解码入口、透明辅助层路径、EXIF 方向补偿与失败诊断
heic_metadata.go   HEIF 主图属性与 EXIF item 提取、ICC 封装、序列和保护声明检测
png_lossless.go    纯 Go PNG filter 搜索编码器（无损输出，标准库编码作为基线）
clipboard.go       压缩结果复制、剪贴板防覆盖与 Markdown 链接
animation.go       动图帧数检测（GIF/WebP/APNG，按内容嗅探）：走文件结构计数，不解码像素
screenshot.go      快捷键截图、剪贴板取图与截图归档
overlay.go         Windows 框选浮层的跨平台内核：选区状态机、DIP→物理像素换算与纯黑检测
overlay_windows.go Windows 浮层窗口与 GDI 抓屏（build tag 隔离；GDI 部分改编自 kbinani/screenshot，MIT，见 LICENSE-kbinani-screenshot.txt）
overlay_other.go   非 Windows 平台的空实现
overlay_test.go    坐标换算、纯黑检测与取消路径测试
decorate.go        截图外观美化：圆角、描边、投影与背景
patterns.go        背景图案：day-card 的 15 种纯代码绘制图案
backgrounds.go     照片背景：内嵌的四张 day-card 照片、模糊/压暗与缩略图
updater.go         应用内更新：检查新版本、下载安装包，安装前退出应用并打开安装包
compressor_test.go 后端测试
screenshot_test.go 截图与设置归一化测试
i18n.go            语言选择解析、Go 侧 tr() 与页面识别的稳定错误码
locales/           中英文文案目录（zh-Hans.json / en.json）与生成的 Go 访问器
index.html         应用界面结构
src/main.ts        状态管理、渲染与交互
src/watch-folder.ts 监听偏好、处理计数、错误与超限提示，及浏览器 demo 说明
src/outcome.ts     只读结果与保留原图、画质、目标未达、错误的统一展示
src/i18n.ts        页面语言选择、data-i18n 标记填充与错误码
src/locales.ts     由 locales/*.json 生成的类型化文案访问器
src/style.css      设计系统与响应式布局
src/mygo.ts        MyGo 自动生成的类型安全 IPC 客户端
mygo.config.ts     应用名称、标识符、版本与构建配置
.github/workflows  CI 与发布工作流
docs/              界面截图与子系统说明
testdata/benchmark/ 固定压缩基准图、生成器与 baseline.json
testdata/issue-51/  真实 HEIC 照片、方向/透明/损坏样本与来源许可
site/              官网静态页（GitHub Pages），无构建步骤
site/video/        介绍视频成品，及生成它的分镜（src/）与脚本（render.mjs）
```

## 开源致谢

- [MyGo](https://github.com/egoist/mygo) — MIT
- [disintegration/imaging](https://github.com/disintegration/imaging) — MIT
- [gen2brain/webp](https://github.com/gen2brain/webp) — BSD-3-Clause，内含 [libwebp](https://chromium.googlesource.com/webm/libwebp)（BSD-3-Clause）
- [gen2brain/heic](https://github.com/gen2brain/heic) — MIT；纯 Rust HEIC 解码器的 WASM 经 [wasm2go](https://github.com/ncruces/wasm2go) 转译为纯 Go，随应用编译
- [gen2brain/h265](https://github.com/gen2brain/h265) — MIT；用于透明 HEIC 的纯 Go 解码，保留上游解码器署名
- [golang.org/x/image](https://pkg.go.dev/golang.org/x/image) — BSD-3-Clause
- [kbinani/screenshot](https://github.com/kbinani/screenshot) — MIT（Copyright (c) 2016 kbinani；Windows 截图浮层的 GDI 抓屏改编自其 windows.go，许可全文见 [LICENSE-kbinani-screenshot.txt](LICENSE-kbinani-screenshot.txt)）
- [magpie](https://github.com/yetone/magpie) — 界面语言参考（未包含其代码）
- [magpie-community/plugins](https://github.com/magpie-community/plugins/tree/main/packages/day-card) — 美化工作台的四张照片背景，MIT（Copyright (c) 2026 magpie-community contributors；上游 NOTICE 只排除 Amp 标，照片在授权内；文件原样内嵌，见 [resources/backgrounds/NOTICE](resources/backgrounds/NOTICE)）

AnyPic 的界面与实现为本项目原创，以 [MIT](LICENSE) 许可证发布。
