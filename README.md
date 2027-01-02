# AnyPic v2 · M9（一键交付、响应式布局、开机启动与截图快捷键）

AnyPic 重写为 **Rust + CPUI**（立即模式、CPU 渲染、无 webview）后的版本，当前代码为 **0.10.0 开发版**，尚未正式发布：
JPEG / PNG 批量压缩、自动 JPEG 质量、主屏框选截图、剪贴板、参数记忆、美化、完整成品预览与队列多选 / 筛选；M9 将交付简化为 **截图 / 导入 → 直接复制成品或导出**，无需先点压缩。已有成品直接复用，未完成项在明确点击后自动处理，**不做原图 / 成品对比，不增加预设或模板管理**。按用户追加要求，同版增加一个默认关闭的「开机启动」开关，直接管理系统登录启动登记，不增加启动模式或管理弹层。本轮进一步重构主窗口：常规窗口左侧设置、右侧图片队列，小窗口改为顶部紧凑设置带；底部明确「导出全部」，批量动作只在有选择时出现。截图快捷键现可点击直接录入、自动保存；冲突或保存失败保留旧键。

下面的 M1–M8 章节保留为历史记录，当前行为以 M9 为准；现有 `dist/` 仍保留 0.6.0 候选包。

0.9.0 提交 `d481f7f` 对应的 [macOS CI](https://github.com/kidultx/AnyPic/actions/runs/53150716497) 与 [Windows CI](https://github.com/kidultx/AnyPic/actions/runs/53150716472) 已成功生成三平台开发包；这些属于历史版本。**0.10.0 本次按用户明确要求提交推送开发分支，由 GitHub 原生 CI 生成 Intel / ARM macOS DMG 与 Windows x64 便携 ZIP**；实际成功、附件及校验和以对应提交的 Actions 记录为准，不把历史包或启动冒烟当作本期通过的证明。本机不重建或覆盖 `dist/` 历史候选。
范围见 [SCOPE.md](SCOPE.md)；**2026-12-27 19:49 Kelvin 收窄：主要处理截图，只做 JPEG / PNG；WebP / HEIC / 动图 / 元数据都不做。**
M4 的起因是 Kelvin：「再添加一个是否截屏快捷键设置与截屏是否直接复制到剪切板就可以发版了」。

M1 的设计调整（2026-12-27）也仍然有效：没有「质量」滑杆，JPEG 在 30–92 内以 SSIM ≥ 0.98 为搜索目标自动选最低质量，质量只在悬停时显示。Q92 仍未达标时会用 Q92；目标体积约束也可能降低质量，因此 SSIM 不是无条件保证。

## M9 做了什么（0.10.0 开发版，2027-01-02）

### 直接得到成品，不必先压缩

1. 截图、拖入、粘贴或选择 JPEG / PNG 入队。
2. 直接点击行级「复制」、预览内「复制成品 / 导出当前」、选择后的「导出所选」或底部「导出全部」。未处理项自动按当前已生效参数处理，再交付成品；已完成项直接复用。
3. 查看明确的成功或失败提示。压缩 / 重试仍是可选操作，不是交付前的必经步骤。

| 入口 | 交付范围 |
| --- | --- |
| 行级复制 / 预览内复制成品 | 仅这一张图片 |
| 预览内导出当前 | 仅当前稳定 ID，不连带其它行 |
| 导出所选 | 点击时的全部所选，包含隐藏选择 |
| 底部「导出全部」 | 完整队列，不受搜索 / 状态筛选收窄 |

- Pending / Failed 在本次明确点击后处理，失败项重试一次；不后台循环重试，不在导入时无提示复制 / 导出。沿用记住的格式、长边、已应用目标体积和美化参数，一键交付本身不增加配置开关、预设或模板。
- Done 复用完整 `Arc<Output>`，不重新压缩、不交付预览的裁切 / 缩放像素；原文件删除后已有成品仍可交付。JPEG 的剪贴板 PNG 准备仍走原有单飞 worker，不修改队列成品。
- 点击冻结真实队列顺序的 ID 和导出位置，之后改变选择 / 搜索 / 筛选不会改掉本次任务。处理中及阶段衔接都锁定结构与参数，未选结果和导出状态不变；已有成品仍可按单飞规则复制。
- 复制处理失败不写剪贴板，也不拿原图或旧结果替代。导出仅保存本范围的成功成品，分别报告处理失败、导出失败和真正不适用的跳过项；全部处理失败时不启动写入。
- 导出沿用 `-anypic` 后缀、真实扩展名、编号避让、相同字节复用与失败残片清理，不覆盖原图。已知无效目录先拒绝，不为无效导出先处理图片。
- 预览内一键处理完成后自动显示成品，再绑定最终复制来源；手动打开 / 切图 / 关闭仍取消未提交复制，保留运行中的 receiver 至收尾。已接受的导出在关闭 / 切图后继续完成。带输入的整帧仍延后剪贴板提交。
- 原始截图保存及已有「截图后复制到剪贴板」行为不变：仍交付无美化的原始 PNG；新增处理后交付只由明确点击触发。

### 图片队列成为主工作区

- 宽度 **≥800px**：左侧约 **232px** 设置栏，右侧队列填满剩余空间；顶栏和底部交付栏贯穿窗口。宽而矮的窗口仍使用双栏，不再由高度机械切换布局。
- 宽度 **<800px**：格式、缩放、目标体积在顶部等宽重排，队列使用全宽。处理设置带最多约 112px，超出的自定义输入、错误和导出位置在其中滚动，不挤走应用开关或交付动作。
- 参数与导出位置独立滚动；两个截图开关及开机启动留在「应用行为」区域，常规窗口固定在设置栏底部。不增加「更多设置」、折叠步骤或新管理弹层。
- 无选择时不显示四个批量动作和「取消选择」；选择后始终使用完整的「压缩所选 / 重试所选 / 导出所选 / 移出所选」文案，继续披露隐藏选择。
- 底部固定约 20px 反馈 / 进度行和 40px 动作行，主要动作明确为「导出全部」，「压缩全部 / 重试失败」仍是可选次要操作。长通知截断但保留完整值和 tooltip，失败关键文字仍直接可见。
- 保留 64px 行高、64×48 缩略图、稳定 ID 和原生虚拟列表；断点重排和批量栏收起不重置搜索焦点、编辑光标或队列滚动。空队列与零匹配使用居中的独立引导。

### 截图快捷键可以直接修改

1. 在「应用行为」中点击当前组合键（默认 macOS **⌥⌘S**、Windows **Ctrl+Alt+S**）。也可用 Tab 聚焦进入录入。
2. 按下新组合键，成功后自动生效并记住，下次启动继续使用；不需要输入配置语法或再点保存。
3. Esc、Tab、点击其它控件或窗口失焦取消，原键不变。冲突 / 不支持显示「未修改」及详情，可直接按另一组合重试；保存失败也保留旧登记和旧配置，不假成功。

- 字母、数字、支持的标点 / 编辑键需要 Command、Ctrl 或 Alt；F1–F12 可单独使用。Esc / Tab 是取消键，不接受裸字母、仅 Shift 或不支持的字符。
- 「启用截图快捷键」关闭时仍可修改并保存，但不登记系统；再次开启使用已保存的键。启用意图与运行时可用状态分别处理，启动暂时拒绝不抹掉已保存的选择。
- 先取得新键并保存，成功后才释放旧键。录入不会同时截图、复制文字或粘贴图片，也不会激活旁边的按钮；不影响完整成品、已接受复制 / 导出或开机启动观察。
- 新配置成员是 `v2_shot_shortcut_binding`，保存规范文本；旧文件缺失 / 无效时使用默认，读取不修复写回，未知 / 旧版成员继续保留。

### 一个默认关闭的「开机启动」开关

- 在「应用行为」区域的两个截图开关下方直接开启 / 关闭，支持单击和 Tab / Space；含义是**登录系统后正常打开 AnyPic 主应用**，不增加后台隐藏 / 最小化启动或托盘模式。
- 首次安装没有本应用登记时默认关闭，已有登记从系统读取，不擅自重置。只在明确改变开关时修改系统启动项；不另存 `settings.json` 布尔值，不因打开应用、重绘、保存其它参数或退出而重新登记 / 注销。
- 后台检查 / 设置单飞，期间禁用重复操作，完成后回读实际状态。明确显示关闭、已登记 / 已启用、待系统允许、不可用或错误，不把 API 失败或未知状态显示成成功；主窗口重新获得焦点只读取外部更改，不自动重建启动项。
- **macOS 13+**：使用系统主应用登录项；从 `/Applications` 或 `~/Applications` 下的已安装 `.app` 运行，需满足系统签名要求。裸开发二进制、临时包或 DMG 中运行时提示安装到「应用程序」。待允许显示「已登记，尚未生效」，可用同一开关取消，不绕过系统授权。
- **Windows**：只管理当前用户 Run 中固定的 `AnyPic` 值，存带引号的当前绝对 EXE 路径；无管理员权限、启动参数或计划任务。同名项冲突 / 异常时不覆盖或删除；「已登记」不保证系统启动应用开关或策略允许运行。建议在长期保留的位置开启，移动 EXE 后旧登记不会自动改写。
- 退出不取消启动登记，关闭开关不退出当前应用；不影响已接受的一键复制 / 导出、完整成品或其它参数保存。原有模态、截图与关闭淡出护栏继续生效。

### 本期验证与分发状态

快捷键 / 配置新增 **35 项回归**，覆盖规范文本与兼容、先登记 / 保存 / 释放的事务、关闭修改零登记、拒绝 / 保存失败保持旧键、真实组合键与当前全局键事件、焦点 / 同帧护栏、复制及处理中结果保持。`cargo test --locked shortcut` 筛选的 **38 项通过**，其它配置回归也包含在全量检查中；均使用受控临时配置与 fake，不改实际系统快捷键。

快捷键阶段生成并校验 **48 张**合成 PNG（六尺寸 × 浅色 1× / 深色 2× × 录入 / 成功 / 冲突 / 关闭保存），已实际查看 **9 张**。CI 密度修正后重新生成并校验 48 张，重新查看最小录入 / 成功 / 冲突、2× 深色及宽矮成功五张；另四张已查看的常规 / 窄高代表画面与前一轮 SHA-256 相同。CRC、尺寸、解压行与 SHA-256 通过。下方此前布局 / 启动图保留为历史，不冒充本次录入画面。

可修改截图快捷键完成后的本机全量 **355 项测试通过**（较 0.9.0 新增 101 项：一键交付 28 + 开机启动 29 + 布局 9 + 快捷键 / 配置 35），`cargo fmt --check`、严格全 targets Clippy 与 release 构建通过。当前 release 是 x86_64 Mach-O，包含 ServiceManagement framework 加载依赖。Windows MSVC 普通 / 静态 CRT 两套 flags 的全 targets check / 严格 Clippy 四项均在最后输入护栏修改后重新通过；这些是 Mac 上的跨目标检查，不是 Windows 原生执行。

启动专项 `startup_` **30 项通过**（29 项新增 + 1 项历史），覆盖惰性构造、系统回读 / 焦点恢复、明确开 / 关、拒绝 / 待允许 / 断开、单飞与退出不注销、Windows UTF-16 / 长度 / 冲突，以及原生单击 / Tab / Space、模态 / 淡出和一键交付保持。

新增 **9 项布局回归**通过：640×520 / 860×680 / 640×800 / 980×520 / 799×520 / 800×520、浅 / 深色、1× / 2× 共 24 组基础几何；最小窗口无选择时至少两行完整图片，长设置 / 错误 / 选择 / 进度组合至少一行。另验证独立滚动、跨断点焦点 / 光标 / 列表位置、隐藏选择、自定义目标 Enter / 应用和批量栏收起不误触。

首次 Windows 原生 CI 在提交 `b8fb40f` 上为 350 项通过、2 项失败：最小窗口列表仅有 123px，不够两行 128px，未生成 Windows 包。随后将高度 <600px 的工作区间距收紧为 4px，给平台字体度量留余量；不缩小图片行 / 控件，不放宽或跳过断言。修正后的原生 CI 和附件结果以新提交记录为准。

快捷键追加前的布局阶段曾生成并校验 **35 张**合成 PNG，已实际查看 **9 张**：常规、最小、宽矮、窄高、2× 深色、隐藏选择、组合错误 / 进度、空队列和零匹配；校验包含 PNG CRC、尺寸、解压行与 SHA-256。它们与此前启动设置的 12 张图 / 7 张已查看、更早交付阶段的 16 张图 / 5 张已查看均保留为历史证据，不冒充最新快捷键画面。这些图使用 fake 启动后端，不是原生窗口或用户桌面截图。详细结果见 [0.10.0 开发说明](docs/releases/0.10.0.md)。

重生成合成证据（新目录、受控后端；不启动真实窗口，不访问系统启动项、剪贴板或用户桌面）：

```sh
qa_dir=$(mktemp -d "$PWD/target/qa-m9-offscreen.XXXXXX") &&
ANYPIC_M9_SNAPSHOTS="$qa_dir" cargo test --locked delivery_ -- --nocapture

startup_dir=$(mktemp -d "$PWD/target/qa-startup-offscreen.XXXXXX") &&
ANYPIC_STARTUP_SNAPSHOTS="$startup_dir" cargo test --locked startup_ -- --nocapture

layout_dir=$(mktemp -d "$PWD/target/qa-layout-offscreen.XXXXXX") &&
ANYPIC_LAYOUT_SNAPSHOTS="$layout_dir" cargo test --locked main_ui::tests -- --nocapture

shortcut_dir=$(mktemp -d "$PWD/target/qa-shortcut-offscreen.XXXXXX") &&
ANYPIC_SHORTCUT_SNAPSHOTS="$shortcut_dir" \
  cargo test --locked shortcut_native_controls -- --nocapture
```

本次仅按用户要求提交推送、由 CI 生成开发包，不自动创建 PR、合并、tag 或正式发布；不覆盖历史 `dist/`，也未替用户修改实际系统快捷键或开启 / 关闭系统启动项。原生窗口 / 真实系统剪贴板与截图、实际快捷键登记与重启恢复、macOS 签名 / 授权接受、两平台真实登录启动及 Windows 客户端完整验收 **未执行**，fake、离屏帧、框架链接、跨目标检查和历史 CI 不替代它们。

## M8 历史功能（0.9.0 开发版，2027-01-01）

### 选择与查找

- 每行使用原生复选框，Tab / Space 可操作；缩略图仍独立打开预览，不用点击图片代替选择。
- 文件名不区分大小写的子串搜索，配合「全部 / 待处理 / 已完成 / 压缩失败 / 导出失败」。待处理只指 Pending；处理中在「全部」可见，导出失败仍属于已完成，不与压缩失败混淆。
- 「全选可见」作用于**当前搜索 / 筛选的全部匹配项**，不是只有屏幕里那几行；支持部分选择状态，取消全选只取消当前匹配项，「取消选择」则清空整个选择集合。
- 显示可见 / 总数、已选 / 隐藏选中数及每种操作可处理数。手动改变搜索或筛选会清空选择，后台状态变化保留已选 ID；隐藏项仍在选择里，操作提示明确包含它们。
- 新加入项不自动选中，移出后重加获得新 ID；选择 / 搜索 / 筛选不保存到配置。有效参数变化仍使全队列结果失效，但保留存在的选择并重新计算可处理数。
- 搜索中的 Ctrl/Cmd+V 和 Ctrl/Cmd+A 归文本编辑器；同帧 Tab / 指针切换或移出后恢复搜索焦点时不抢先读取图片剪贴板。过渡帧不自动重放图片粘贴，焦点稳定后可重新按粘贴；不增加队列全局 Ctrl/Cmd+A、范围拖选或 Shift 范围选择。

### 操作所选，不影响其它行

| 操作 | 可处理状态 |
| --- | --- |
| 压缩所选 | 待处理或压缩失败 |
| 重试所选 | 仅压缩失败 |
| 导出所选 | 所有成功成品，包括已导出或导出失败项 |
| 移出所选 | 原生确认后从队列移出，不删除任何文件 |

- 点击时冻结所选 ID，按真实队列顺序提交后台任务；之后改变选择 / 筛选不会改掉已接受的任务。本次成功 / 失败 / 跳过数量只统计这一范围，不混用全队列状态。
- 导出直接使用完整已编码成品，不重新压缩，保留真实扩展名、同名编号避让、相同字节复用与残片清理。未选的原文件、结果和导出状态保持不变；有未选待处理项时仍保留「压缩」入口。
- 忙时可以查找 / 筛选 / 勾选，但处理、移出和队列结构修改不可用；处理入口再次检查忙态，worker 使用原始索引而非过滤后的行号。
- 批量移出显示数量和少量文件名，明确不删除原图、截图 / 粘贴文件或历史导出；取消 / Esc / 遮罩保留队列和选择。确认时重新验证快照，移出复制来源会作废旧意图并保留进行中 receiver 至收尾，不让迟到复制发布旧图。
- 移出确认与预览 / 美化 / 截图互斥，首帧、同帧多 pass 和关闭淡出均阻挡底层粘贴 / 拖入 / 选择器返回 / 截图热键。预览仍按**完整队列**切图，不受搜索或筛选影响。
- 原有底部「压缩 / 导出 / 重试失败 / 清空」仍作用于**完整队列**，不因筛选而收窄；要限定范围，请使用所选工具栏。

### 本期实际验证

| 检查 | 结果 |
| --- | --- |
| 格式 / 全量测试 | `cargo fmt --check` 通过；`cargo test --locked`：**254 passed, 0 failed, 0 ignored**；较 0.8.0 新增 35 项（纯状态 15 + 主应用 20） |
| 严格 Clippy / release | 锁定依赖的本机全 targets 严格 Clippy 与 release 通过；当前二进制为 `target/release/anypic` |
| Windows MSVC 跨目标 | 普通及静态 CRT flags 的全 targets check / 严格 Clippy 通过；没有原生 Windows 执行或链接 exe |
| 真实 CPUI 离屏交互 | 搜索 / 状态筛选、复选框 / Space、三态全选、所选任务、确认 / 取消 / Esc / 遮罩、焦点与同帧输入、非零淡出、实际选择器请求 ID 的合成返回通过 |
| 受控任务与复制 | 非成员 / 重复 / 无效索引回复、断开仅处理提交项、快照统计、完整成品复用、未选 Pending 入口、移出后的迟到复制与重新复制通过 |
| 画面检查 | 已查看 640×520 / 860×680、浅 / 深色与 1× / 2× 的 500 张长文件名队列、滚动、确认和零匹配等 11 张合成离屏图 |
| 原生窗口 / 系统剪贴板 / 截图 / Windows 客户端 | **本期未执行**；离屏帧、跨目标检查和历史结果不替代它们 |
| 远程 CI / DMG / ZIP | 推送后由 GitHub 原生 CI 构建三平台开发包；实际成功与附件以对应提交的 Actions 记录为准，本机不覆盖历史 `dist/` |

回归实际发现同帧 Tab 切入搜索时图片粘贴会过早读取，已加跨 pass 的整帧焦点切换护栏。独立只读复查另指出移出后程序恢复搜索焦点的首帧也会漏入图片处理；新增测试先复现读取 spy 为 1，再扩展护栏后验证为 0，覆盖有 / 无文本和零 / 非零动画，焦点稳定后的新文本粘贴正常。所有验证均注入文本和图片读取 spy，不访问真实系统剪贴板；原生普通文本的可访问内容使用 value 而不是 label，零匹配断言按真实接口校验。

重生成本期离屏证据（仅合成像素，不启动真实窗口）：

```sh
qa_dir=$(mktemp -d "$PWD/target/qa-m8-offscreen.XXXXXX") &&
ANYPIC_M8_SNAPSHOTS="$qa_dir" cargo test --locked batch_ -- --nocapture
```

详细规则、验证和发布边界见 [0.9.0 开发说明](docs/releases/0.9.0.md)。本期不做对比、排序 / 撤销、复杂右键、预设、托盘、更多格式或依赖升级；本次按用户要求提交推送开发分支以触发开发包 CI，不自动创建 PR、合并、打 tag 或正式发布。

## M7 历史功能（0.8.0 开发版，2027-01-01）

### 轻量成品预览，不做对比

1. 点击队列缩略图打开「图片预览」。完成项显示当前**完整成品**，包含已生成的边框 / 留白；未处理、处理中或失败项显示当前原文件并明确状态，压缩完成后自动显示成品。
2. 使用「适应窗口」或「100%」、滚轮缩放、拖动平移。「100%」是一图像像素对应一设备像素，适应窗口不放大小图；透明区域使用棋盘底，图片外留白是主题底色。
3. 点「上一张 / 下一张」或用左右键按队列顺序切图，首尾不循环。Esc、遮罩或「关闭」退出；切图会回到适应窗口。
4. 「复制成品 / 导出当前」使用完整已编码结果，**不重新压缩、不复制屏幕缩放或裁切后的像素**。完成项不依赖原文件仍存在；非完成项禁用这两个按钮，预览解码失败也不会把成功的压缩结果改成失败。

- **没有**分割线、并排、原图 / 成品切换或差异分析；原图缩略图和美化设置里的固定样式示意仍只是辨认 / 设置辅助。
- 信息显示实际 JPEG / PNG、完整尺寸、体积和「已美化 / 未压小 / 未达目标 / 透明 → PNG」。体积变化明确**相对导入记录**，不承诺压缩时的原文件历史快照。
- 已有压缩 / 导出任务可继续；预览与美化设置 / 截图互斥，底层粘贴、拖入、选择器返回和截图热键不能绕过预览或关闭淡出。
- 打开 / 切图 / 关闭 / 来源变化会使尚未提交的复制意图失效，仍保留原单飞 worker 和整帧输入护栏；已接受的单项导出即使关闭预览也继续完成。若打开预览时旧复制尚在收尾，先等待 worker 结束，再重新点击「复制成品」；已写入系统剪贴板的内容不会因此清除。
- 单项导出仅更新当前项，复用同名避让、相同字节复用和残片清理；其它成品、导出状态和待处理项保持不变，有待处理项时主按钮仍回到「压缩」。
- 一个后台解码任务加一个最新请求槽，稳定条目 ID、代次及来源身份阻止迟到结果覆盖新预览；关闭释放本会话缓存，不堆积解码线程。

### 预览限制

编码输入最多 **64 MiB**，单边最多 **16,384 px**；显式原生解码 + RGBA 转换缓冲合计最多 **256 MiB**，保留 RGBA 缓存最多**两张且合计 128 MiB**。完整像素分配前检查预算并使用可失败分配；这些不是进程 RSS 上限，不包含全部库内部内存、既有队列结果或窗口帧缓冲。过大、损坏、APNG 或读取失败会显示错误，现有压缩结果仍保留。

预览保留 straight alpha，16 位输入转换为 8 位显示，不修改已编码结果；只解码 JPEG / PNG，不新增 EXIF 方向处理、ICC 色彩管理、格式支持或依赖升级。详细范围见 [0.8.0 开发说明](docs/releases/0.8.0.md)。

## M7 验证（2027-01-01）

| 检查 | 实际结果 |
| --- | --- |
| `cargo fmt --check` | 通过 |
| `cargo test --locked` | **219 passed, 0 failed, 0 ignored**；macOS 0.7.0 基线 184 项，本期新增 35 项 |
| `cargo clippy --locked --all-targets -- -D warnings` | 通过 |
| `cargo build --release --locked` | 当时通过；`target/release/anypic` 随当前版本构建更新，不是保留的 0.8.0 回退包 |
| Windows MSVC target 检查 | 普通和 `-C target-feature=+crt-static` 两种设置的全 targets `cargo check` / 严格 Clippy 均通过；只是 Mac 上的跨目标检查，不是 Windows 原生测试或 exe 运行 |
| 纯模块 / 受控状态 | 完整 JPEG / PNG、straight alpha、16 位转换、APNG / 预算拒绝、分数 DPI、缩放平移、单飞 / 缓存 / 迟到结果失效通过 |
| 真实 CPUI 离屏帧 | 缩略图点击、Fit / 100%、滚轮 / 拖动、切图 / 关闭、Tab 后同帧左右键、复制 / 单项导出及模态输入护栏通过；含真实选择器请求 ID 的合成返回与非零关闭动画，不启动系统选择器 |
| 画面检查 | 已查看合成内容的 640×520 深色、860×680 浅色及 2× 深色离屏图；成品、图片外底色和底部按钮可见，不是原生窗口 / 桌面截图 |
| 历史候选保护 | 未运行打包脚本；现有 `.app` 版本仍为 0.6.0，旧 DMG SHA-256 与 M5 记录一致 |
| 0.8.0 原生窗口 / 系统剪贴板 / Windows 客户端 | **未执行**；历史验收、0.7.0 CI、离屏帧和跨目标编译不替代它们 |
| 0.8.0 分支 CI / DMG / Windows ZIP | 提交 `8ddbd94` 对应两套工作流成功；Intel / ARM macOS 各 219 项，Windows 217 项与隔离启动冒烟通过，三份开发附件上传成功；不是完整真机验收 |

回归测试实际复现并修复了同帧 Tab 后左右键仅重放给新焦点控件、无法切图的问题；原美化提示文案兼容性已恢复。新选择器测试曾误设「选择目录会自动切换保存模式」，按既有行为修正测试后通过，未为测试改变产品语义。

独立只读复查提出「打开预览不应作废旧复制」的建议；这与已确认的意图失效规则不符，因此没有删掉该护栏。新增实际缩略图点击回归已覆盖运行中 / 已完成但延后提交的两种旧复制：不发布旧图、保留单飞接收端、收尾后重新复制完整成品并只提交一次。

重新生成仅含合成内容的预览图（不启动原生窗口或操作系统剪贴板）：

```sh
qa_dir=$(mktemp -d "$PWD/target/qa-m7-offscreen.XXXXXX") &&
ANYPIC_M7_SNAPSHOTS="$qa_dir" cargo test --locked preview_shows_actual_framed_output
```

本期按用户要求提交推送开发分支，触发版本化开发包 CI；不自动创建 PR、合并、打 tag 或正式发布。原生端到端验收需本期另行授权与设备条件。

## 0.6.0 历史候选状态

这是保留的本地候选版本，**尚未正式发布**；安装包是 x86_64、ad-hoc 签名，未公证。

- [发布说明、候选包信息与发布前清单](docs/releases/0.6.0.md)
- [macOS 安装、升级和回退指南](docs/INSTALL.md)
- [本地 PR 草稿（未创建远程 PR）](docs/releases/0.6.0-pr.md)

「队列恢复」指失败重试和移出后重加，不是重启恢复队列；退出前请完成导出。推送、创建 PR、合并、打 tag 和正式发布均需另行确认。

## M6 做了什么（0.7.0 开发版，2027-01-01）

### 轻量截图卡片美化

1. 在标题操作区点「美化…」，打开原生设置弹层，再开启美化。默认关闭，不改变原有压缩行为。
2. 选择纯色背景、留白、截图圆角，以及细描边 / 轻阴影。点「应用」提交；取消、Esc 或点击遮罩只丢弃草稿。
3. 添加图片后点「压缩」，再使用行级「复制」或「导出」。美化像素在处理时生成一次，复制和导出共用同一成品；更改已生效样式后须重新压缩。

| 选项 | 范围 | 开启后的默认值 |
| --- | --- | --- |
| 背景 | 雾白 `#F3F4F6` / 墨灰 `#1F2937` / 浅紫 `#EEF2FF` / 浅蓝 `#DBEAFE` | 浅紫 |
| 留白 | 紧凑 / 标准 / 宽松，内容短边的 4% / 8% / 12%，四舍五入后限制在 12–256 px | 标准 |
| 圆角 | 关闭 / 小 / 中，内容短边的 0% / 1.5% / 3%；小 / 中上限为 16 / 32 px，且不超过短边的一半 | 中 |
| 细描边 | 开 / 关，自动选择对比色及 1–2 px 宽度，位于内容外侧 | 开 |
| 轻阴影 | 开 / 关，一种柔和外侧阴影 | 关 |

- 样式对全队列生效，不是逐图编辑工作台。弹层显示固定合成图的**样式示意**，不是队列原图预览或成品对比；队列缩略图仍用于辨认原图。
- **只影响处理后的复制 / 导出**：不覆盖源文件，不改变原始截图保存，也不改变「截图后复制到剪贴板」的原始 PNG。
- 美化属于主动编辑。即使成品变大，也不会回退原图而丢掉边框；行和汇总显示「省 N% / 增大 N% / 无变化」，美化结果标记「已美化」及最终尺寸，体积目标未达独立提示。
- 开启美化时，缩放选项限制**最终画布长边**，不是仅限制里面的截图；不放大内容，最多实际缩小一次。最小画布也无法装下或新增美化缓冲超过 256 MiB 时明确报错，建议设置缩放后重试。预算不包括源图解码和既有 JPEG / SSIM 工作内存，不是进程 RSS 上限；样式示意使用独立 4 MiB 预算。
- JPEG 仍在 30–92 内自动搜索质量，使用画布中**内容区域**的 SSIM，避免纯色背景抬高评分；0.98 仍是搜索目标，不是无条件保证。PNG 对美化后的像素无损，目标体积只用于检查。
- 源图带透明时，即使铺了不透明背景，选择 JPG 仍沿用透明保护并输出 PNG。仅压缩时的格式、无损及「未压小保留原字节」规则保持不变。
- 沿用既有像素格式与元数据边界：不自动处理 EXIF 方向，不保留重编码的 EXIF / ICC / XMP；美化画布为不透明的 8 位 RGB，16 位输入及其 alpha 精度不会原样保留。「PNG 无损」指无损编码美化后的 8 位画布，不是原始文件或原始像素格式不变。
- 记住开关和背景 / 留白 / 圆角 / 描边 / 阴影预设，使用 `v2_frame_*` 语义键，保留旧配置的未知成员。关闭状态下仅改变隐藏预设不使结果失效；保存失败会告警，但当次已应用参数仍有效。启动、编辑草稿和取消不写盘。
- 压缩 / 导出忙时不能打开或应用美化设置；美化弹层与截图互斥，应用级粘贴和截图热键不能绕过弹层。

本期不做照片 / 图案 / 渐变背景、窗口标题栏、打码、自由比例或完整单图工作台，也不增加质量滑杆、更多格式或新依赖。

## M6 验证（2027-01-01）

| 检查 | 本轮结果 |
| --- | --- |
| `cargo fmt --check` | 通过 |
| `cargo test --locked` | **178 passed, 0 failed, 0 ignored**；0.6.0 基线 134 项，本期增加 44 项，完整运行 4.71 s |
| `cargo clippy --locked --all-targets -- -D warnings` | 通过 |
| `cargo build --release --locked` | 通过；`target/release/anypic` 为 6,295,624 字节，包版本 0.7.0 |
| 纯像素 / 编码 / 配置 / 状态回归 | 透明缩放边缘、背景 / 圆角 / 外侧描边 / 阴影、预算拒绝、最终画布上限、主动编辑不回退、内容区域 SSIM、源文件不变、复制 / 导出同结果、预设记忆和失效规则通过 |
| 真实 CPUI 离屏帧 | 640×520 深色与 860×680 浅色下，打开弹层、启用、通过下拉框选择背景、应用与重载配置通过；取消 / Esc / 遮罩丢弃草稿，以及弹层拦截应用级粘贴 / 拖入 / 截图热键通过 |
| 独立只读复查 | 对美化几何、alpha 缩放、描边 / 阴影边界、缓冲预算及原字节回退分支未发现高置信度新增缺陷；仅为代码及算术检查，不替代运行时测试或原生验收 |
| 原生窗口 / 真屏幕 / 系统剪贴板 | **本轮未执行**；离屏帧和内存复制结果测试不是原生前台、实际截图或系统剪贴板验收，M5 历史真机结果也不能代替 M6 |
| 0.6.0 候选保护 | 原 DMG SHA-256 与 M5 记录一致，现有 `.app` 版本仍为 0.6.0；未运行打包脚本或覆盖旧候选 |

已查看合成图生成的四种背景样例及离屏 UI 图，未捕获桌面内容，未操作真实用户配置、前台或系统剪贴板。新增帧测试曾因下拉框没有可访问名称失败，补上背景 / 留白 / 圆角的明确名称后复测通过；严格 Clippy 的固定大小像素分块 lint 已作等价修正。源图缩略图和样式示意仍不是成品对比功能。

如需重生成合成样例与离屏 UI 图，可在工作区运行（不启动原生窗口）：

```sh
cargo test --locked
qa_dir=$(mktemp -d "$PWD/target/qa-m6-offscreen.XXXXXX")
ANYPIC_M6_SNAPSHOTS="$qa_dir" cargo test --locked card_dialog_
ANYPIC_M6_SNAPSHOTS="$qa_dir" cargo test --locked card_style_preview_is_bounded_cached_and_uses_no_queue_source
```

0.7.0 保持开发版状态；原生窗口焦点、实际复制 / 导出操作和原始截图自动复制的本轮端到端验收待补。以上为本地开发验收记录；随后按用户要求增加下方 CI，并提交推送开发分支以生成安装包，不自动合并主线、打 tag 或正式发布。

## 0.7.0 历史 CI 与 Windows 增量

以下保留 0.7.0 的流程与提交前验证记录。两套工作流读取 Cargo 版本；随后 M7 / M8 按用户要求推送并成功生成 0.8.0 / 0.9.0 附件，记录见相应开发说明。本次 0.10.0 按用户要求提交推送；本期附件与实际成功以对应提交的 CI 记录为准，历史流程不代表本期结果。

[0.7.0 构建说明与安装边界](docs/releases/0.7.0.md)。工作流为 `.github/workflows/macos-ci.yml`，在 GitHub Actions 中显示为 **macOS CI**：

- 推送任意分支即触发；普通 pull request 和可用的手动触发也受支持。当前开发分支无需合并主线就能自动构建。
- 使用本轮已验证的 Rust 1.101.0，执行格式检查、回归测试、严格 Clippy，然后以 `--locked` 构建、ad-hoc 签名并生成 DMG。
- 在 `macos-15-intel` 和 `macos-15` 分别原生构建 Intel `x86_64` 与 Apple Silicon `arm64`；检查实际二进制架构、应用版本、签名和 DMG 完整性。
- 成功后在该运行的 **Artifacts** 下载 `AnyPic-0.7.0-macOS-x86_64` 或 `AnyPic-0.7.0-macOS-arm64`；每份包含对应 DMG、SHA-256 校验文件和构建信息，保留 30 天，下载可能需要登录 GitHub。
- 两份独立架构包不是 Universal binary；当前为未公证的开发构建，不是正式 GitHub Release。CI 不执行原生 GUI、实际截图 / 系统剪贴板或首次安装验收，也不自动创建 tag、合并或发布。
- 工作流使用只读代码权限和固定 SHA 的官方 actions，不需要签名证书或发布 token。0.6.0 文档仅保留编写时的历史状态；本次一并提交文档，不重建或覆盖本地 0.6.0 候选包。

### Windows x64

新增 `.github/workflows/windows-ci.yml`，在 Actions 显示为 **Windows CI**；原有 macOS 流程保留：

- `windows-2025` 原生 MSVC runner，Rust 1.101.0；格式、回归测试、严格 Clippy、release 均使用锁定依赖，Windows 构建 / 测试显式指定 `x86_64-pc-windows-msvc`。
- 静态 CRT、release GUI 子系统；检查实际 PE 架构 / imports、ZIP 清单及解压文件哈希，不只是跨编译一个 exe。
- 成功后下载 `AnyPic-0.7.0-Windows-x86_64` artifact，内含便携 ZIP、`SHA256SUMS-Windows-x86_64.txt` 与 `BUILD-INFO-Windows-x86_64.txt`，保留 30 天。未签名、非安装器、非正式 Release。
- 截图使用主屏原生 GDI；截图 / 粘贴存入重定向后的 Pictures/AnyPic，时间戳用本地时间；Windows 快捷键为 Ctrl+V / Ctrl+Alt+S，配置沿用 APPDATA。
- CI 桌面可用时对**解压后的 exe**做隔离启动冒烟，没有可用桌面时明确 skipped。它不代替实际截图 / 剪贴板、DPI 对齐或 Windows 10 / 11 首次运行验收。
- [Windows 下载、校验、运行与本地打包指南](docs/WINDOWS.md)。不关闭 Defender / SmartScreen 或绕过系统安全提示。

#### Windows 增量：提交前本机验证记录（2027-01-01）

| 检查 | 实际结果 |
| --- | --- |
| `cargo fmt --check` | 通过 |
| `cargo test --locked` | macOS 本机 **184 项通过，0 失败、0 忽略**；含新增 BGRX / 预算 / 分数 DPI / 时间格式和跨平台路径、焦点回归 |
| 严格 Clippy / release | 本机 macOS 全 targets Clippy 与 release 通过 |
| Windows target 检查 | `cargo check --locked --all-targets --target x86_64-pc-windows-msvc` 与同 target 严格 Clippy 通过；只做跨目标编译检查，不是原生运行 |
| 原生 Windows CI / PowerShell | 由本次提交推送后的 Windows CI 解析脚本、实际运行测试和打包；以该提交运行与 BUILD-INFO 为准，不提前记成功 |
| 真实 Windows 桌面完整验收 | 未执行；不使用 macOS 历史结果或离屏帧冒充 |

## 构建、运行与打包（macOS）

**注意：** 下面的打包命令会按当前代码生成 0.10.0，并重新组装 `dist/AnyPic.app`。本轮开发没有运行它，现有 `dist/` 的 0.6.0 候选包保持不变；需要保留旧候选时，请先另存副本。

需要 Rust stable（edition 2024；本机 1.101）和 macOS 13+（`LSMinimumSystemVersion 13.0`）。图片编解码全部是纯 Rust crate，不需要任何 C 库 / 系统图像库。

```sh
source ~/.cargo/env          # cargo 在 ~/.cargo/bin
cargo build --release --locked # 产物：target/release/anypic
./target/release/anypic         # 直接启动主窗口（可带文件/文件夹参数：./target/release/anypic a.jpg b.png）
cargo test --locked            # 单元测试（含状态、配置与后台任务回归）

./scripts/bundle.sh          # 打包当前代码：dist/AnyPic.app（ad-hoc 签名）+ dist/AnyPic-0.10.0.dmg
./scripts/bundle.sh --no-dmg # 只做 .app 和签名，不出 DMG
open dist/AnyPic.app         # 启动打包好的 app
```

`scripts/bundle.sh` 只用 macOS 自带的工具（`sips` / `iconutil` / `plutil` / `codesign` / `hdiutil`）：

1. `cargo build --release --locked`；
2. 组装 `dist/AnyPic.app/Contents/{MacOS/anypic, Info.plist, PkgInfo, Resources/AppIcon.icns}`；
3. 图标：`assets/icon.png`（1024×1024，复制自旧仓库 `~/Project/anypic/resources/icon.png`）用 `sips` 生成 16–1024 每个尺寸，`iconutil -c icns` 打成 `AppIcon.icns`；
4. `Info.plist`：`CFBundleIdentifier com.anypic.desktop`、`CFBundleName` / `CFBundleDisplayName AnyPic`、`CFBundleExecutable anypic`、`CFBundleShortVersionString` / `CFBundleVersion` = Cargo.toml 的 version（当前代码为 0.10.0）、`CFBundlePackageType APPL`、`LSMinimumSystemVersion 13.0`、`CFBundleIconFile AppIcon`、`NSHighResolutionCapable`、`NSPrincipalClass NSApplication`、`CFBundleDevelopmentRegion zh-Hans`；`plutil -lint` 校验；
5. `codesign --force --deep --sign - dist/AnyPic.app`（ad-hoc），再 `codesign --verify --strict`；
6. `hdiutil create -format UDZO` 生成 `dist/AnyPic-<version>.dmg`（当前代码为 0.10.0，内含 `AnyPic.app` 和指向 `/Applications` 的链接）。

启动到窗口出现的时间可以用 `scripts/measure_startup.swift` 量（macOS，按 CGWindowList 里首个窗口出现时刻算）：

```sh
swift scripts/measure_startup.swift "$PWD/target/release/anypic" 7
swift scripts/measure_startup.swift "$PWD/dist/AnyPic.app/Contents/MacOS/anypic" 7
```

## M5 做了什么（0.6.0，2026-12-31）

### 队列可以恢复

- 每行有「移出」：只移出队列、释放内存结果和容量，**不删除原图、截图 / 粘贴落盘文件或已导出文件**；同一文件可重新加入。
- 压缩失败行有「重试」，底部有「重试失败（n）」：仅重新压缩失败项。成功结果、已导出状态和新加入的待处理项不被清空或顺带处理。
- 「未压小」「未达目标」、缩略图失败、复制失败及导出失败不算压缩失败；导出失败可继续用主按钮再次导出。
- 压缩 / 导出期间，移出、清空、重试和编码参数修改不可用；处理入口也检查忙态。行操作在虚拟列表构建后按稳定 ID 执行，迟到缩略图不会写到移出后重加的行。
- 每行采用可截断的两行文字，完整路径、结果与质量在悬停提示里；行尾为操作和滚动条留白，长文件名不再挤掉按钮。
- 虚拟行按稳定 ID 设置 `row_key`，条件显示的复制 / 重试 / 移出及底部按钮各有独立键。重试按钮消失后，焦点不会转移到「清空」；移出一行后也不会误激活相邻行。

### 自定义目标体积

「目标体积」增加「自定义（KB）」：输入正整数后点「应用」或按 Enter 生效，**1 KB = 1024 字节**，与现有预设一致。未提交或无效草稿不影响结果、压缩参数或设置文件；空值、零、负数、小数和溢出会提示错误。

相同的实际目标不会使压缩结果失效，例如自定义 500 KB 与预设 500 KB 等价。JPEG 仍沿用自动质量及目标上限搜索；PNG 仍无损，只能提示是否达标，不保证达到任何指定体积。

### 常用参数记忆

在 M4 的两个开关之外，重启现在恢复：输出格式、缩放长边、**已生效的目标体积**、导出模式及文件夹。只在有效参数被提交或控件确实改变时保存；加载、绘制和编辑草稿不写盘。

配置位置不变（macOS 的 `~/Library/Application Support/AnyPic/settings.json`），M5 管理的完整示例：

```json
{
  "shot_shortcut": true,
  "shot_copy_to_clipboard": true,
  "v2_output_format": "auto",
  "v2_resize_long_edge": 1280,
  "v2_target_bytes": 748544,
  "v2_export_mode": "beside",
  "v2_export_folder": null
}
```

- 新键使用 `v2_` 前缀，保存枚举文本 / 像素 / 字节 / 路径，**不是下拉索引**。目标等价于预设时，重启可以用该预设显示；不保存尚未提交的自定义草稿。
- 继续使用现有 JSON 游标、未知成员原文保留和临时文件 + rename；旧版的 `format` / `presets` 等字段不被覆盖。旧版自己重写文件仍可能丢掉 v2 的键，本期没有文件锁或独立配置文件。
- 新字段缺失或超出支持范围时回到各自默认值；文件语法损坏时默认运行，**启动不会修复文件**。用户明确改变设置时仍沿用 M4 的显式保存 / 修复行为。
- 启动热键注册失败造成的临时关闭，与用户保存的开启意愿分开：修改其他参数不会把原来的「开」永久写成「关」。显式点开关注册失败仍沿用 M4 的退回关规则。
- 恢复的导出目录不可用时保留选择、提示重新选择；不静默改成原图旁。目录检查在单飞后台线程执行，按路径缓存，启动和绘制不做同步元数据查询；重新选择同一路径也会重新检查，并丢弃选择前的迟到结果。尚未检查完成时可以交给导出 worker 尝试，实际写入失败仍保留压缩结果。非 UTF-8 目录不能无损存入 JSON 时明确报保存失败。
- **只有编码参数变化使结果失效**；仅改导出位置不会重新压缩，截图开关也不影响压缩结果。

### 复制与导出可靠性

- 行级复制最多一个 PNG 编码 worker；重复点击不再替换接收端并堆叠线程。即使请求被清空 / 移出 / 改参数作废，也保留接收端直到该 worker 收尾。
- 新截图复制使用新的剪贴板意图序号；旧行级复制晚到时不能覆盖它。带键鼠输入的整帧不提交暂存图片，后续无输入帧再检查来源与意图；即使 CPUI 把 Tab / Enter 拆到同帧的不同 UI pass，也不会先提交、再移出来源。过期结果和错误提示不会覆盖新状态。
- 截图只在成功入队后安排自动复制；开关关闭时不创建剪贴板意图。
- 导出部分写入失败时关闭并清理本次新建的残片，保留写入错误；清理失败附带说明。已有同名文件与重复导出复用的文件不会被删除。故障注入测试不需要耗尽真实磁盘。

### 本期没有扩展

仍只做 JPEG / PNG、主屏框选截图，不增加质量滑杆、预览、多选 / 撤销 / 排序、取消任务、多屏、托盘、单实例、i18n 或更多格式。依赖版本不变；旧有格式、原图保留与透明保护策略不变。

## M5 验证（2026-12-31）

### 自动检查与本地安装包

| 检查 | 最终结果 |
| --- | --- |
| `cargo fmt --check` | 通过 |
| `cargo test` | **134 passed, 0 failed, 0 ignored**；基线 106 项，新增 28 项，最终运行 3.61 s |
| `cargo clippy --all-targets -- -D warnings` | 通过 |
| `cargo build --release` | 通过；二进制 6,160,064 字节 |
| `./scripts/bundle.sh` | 通过；签名后 bundle 二进制 6,226,464 字节，DMG 5,075,598 字节 |
| 版本与签名 | Info.plist 两个版本均为 0.6.0，`plutil -lint` 通过；`codesign --verify --deep --strict` 通过，ad-hoc，未公证 |
| DMG 只读挂载 | 校验通过；内含 AnyPic.app 与 `Applications -> /Applications`，卷内 app 版本 / 签名通过，正常卸载 |
| 启动到首个可见窗口 | 同机各 7 次：0.5.0 基线二进制 median 504.0 ms（383.6–1,166.8）；最终 0.6.0 bundle median 436.3 ms（376.5–544.1）。仅为本机采样，非严格冷启动对照，不据此声称性能提升 |

DMG SHA-256：`6e6c384bba78564f883c97f207924cf49fc5530b813c2503ef717435851783d1`。

基线的 `cargo fmt --check` / 严格 Clippy 原本不通过，本轮做了必要的局部等价 lint 清理及格式统一；编码算法和依赖版本未升级，Cargo.lock 仅改变自身包版本。

### 原生功能验收

使用本轮 0.6.0 的 `dist/AnyPic.app/Contents/MacOS/anypic`，独立 HOME、测试图片及导出目录；不是旧 Go app 或 Web demo。截图保存 / 自动复制与空队列最小窗口用未加驱动的最终包检查。用户另行允许短暂前台验收，并手动授予 macOS 辅助功能权限后，使用外部输入驱动的全局 HID 事件补齐实际拖放、原生选择器重加和全局快捷键；最终包未注入 dylib，也未模拟应用回调。深色、长队列末尾滚动的较早检查另用仅作用于隔离进程的 AppKit 驱动，不等同于物理触控板或系统主题切换验收；前台补测的未注入实例也实际呈现深色。所有驱动均不改产品代码、bundle、DMG 或全局设置。收口的焦点 / 多 pass 修复另用真实 CPUI 离屏帧回归。

| 操作 | 本轮观察 |
| --- | --- |
| 参数恢复与重启 | 自动格式、长边 1280、自定义 731 KB 和指定文件夹恢复；有效目标改为 500 KB 后重启显示 500 KB 预设，两个关着的截图开关保持关闭；启动不改设置 |
| 自定义目标 | 0 提示错误，有效目标和设置文件哈希不变；提交 `0500` 生效为 500 × 1024 字节，旧配置的额外嵌套成员保持不变 |
| 压缩与长文件名 | 3 张 PNG 成功，1 张故意损坏的 JPG 失败；两行详情、缩略图及复制 / 重试 / 移出按钮可用 |
| 复制与导出 | 复制的 PNG 为 2,140 字节，与对应导出文件逐字节相同；导出 3 个结果 |
| 重复导出与失败重试 | 未生成相同结果的重复文件；仅重试损坏 JPG，成功结果的导出哈希不变 |
| 粘贴 | PNG 成功落盘入队；补测仅发送一次 `⌘V`，队列从 1 行增加到 2 行，隔离目录只新增 1 个 `paste-…png`，与测试 PNG 逐字节一致 |
| 移出 | 源行消失，其原图和已导出的文件都还在，其余行保留；补测移出 `picker-readd.png` 后原图仍在，7 份图片 / 拖放测试源的 SHA-256 均未改变 |
| 选择器移出后重加 | 队列 1 → 0 → 1；真实 `NSOpenPanel` 中通过全局「前往文件夹」按键、原生路径字段及「打开」重新选择 `picker-readd.png`，只加入一次，源文件哈希不变 |
| 实际跨进程文件 / 文件夹拖放 | 独立原生 `NSDraggingSource` 输出文件 URL，全局 HID 鼠标拖动实际完成目标入队：文件使队列 1 → 2；清空后拖入 `drag-items` 文件夹，队列 0 → 2，包含 `drag-first.png` 与 `drag-alpha.png`。同时检查源侧会话和目标原生行 / 计数，不以发送回执代替结果 |
| 501 张目录导入与末尾滚动 | 原生窗口显示 500 张，明确提示 1 张超限未加入；进程内 AppKit 滚轮事件使实际窗口显示最后的 `queue-499.png`，缩略图 / 移出按钮和总数正常。移出该项后总数变为 499，原文件仍在；501 份输入字节均未改变 |
| 截图保存与自动复制 | 最终包两次保存并入队：自动复制关时 1164 × 779 px / 160,892 字节，剪贴板计数 46 不变；开时 468 × 737 px / 87,776 字节，剪贴板 PNG 与保存文件逐字节一致。保存尺寸均匹配 UI 提示，不据自动化拖动坐标声称精确框选几何已验证 |
| 截图开关与实际全局快捷键 | 原生 UI 与配置 false / true / false 通过。由另一独立原生应用处于前台时发送全局 `⌥⌘S`：开启后出现真实 1920 × 1080 截图 overlay，Esc 取消且队列仍为 1 张；关闭后再次发送，连续 8 次窗口检查均无 overlay。自动复制保存 / 行为通过，额外嵌套配置保持不变 |
| 最小窗口 | 拖动实际原生窗边框，外框被限制在 640 × 548，内容区 640 × 520；设置控件 / 底部按钮可见。填充深色队列时可见行的移出按钮实际使总数从 499 变为 498；狭小列表视口会裁切缩略图 / 详情的部分区域，不声称整行始终完整显示 |
| 深色 | 较早在隔离进程将 AppKit 外观设为 DarkAqua，实际原生窗口呈现深色，控件、行与超限提示可读；本次前台补测的未注入最终包也呈现深色，已查看选择器重加及拖放后的窗口截图。验收未改系统主题，仍未验证系统主题的实时切换 |
| 最终包再次验收 | 重新打包后的版本再次完成 3 张 PNG 压缩 / 导出，全部导出哈希与前次相同；截图按钮打开主屏 overlay，Esc 取消并返回，队列保持不变且没有保存截图 |
| 测试隔离与恢复 | 只使用隔离配置；各轮剪贴板恢复均精确匹配各自备份，私密备份删除，测试实例和拖放源退出。前台补测期间剪贴板计数 48 不变，结束后精确恢复并核对原前台 / 鼠标位置；7 份测试源及 501 份长队列输入均未改变，候选 DMG SHA-256 不变。含桌面内容的测试截图及其复制文件已删除，仅保留合成测试图的原生窗口截图 |

### 收口回归

- 修复前，两个真实 CPUI 离屏测试分别复现「重试完成后 Enter 触发清空」和「同帧 Tab / Enter 移出来源却仍输出旧剪贴板图片」；修复后相关回归通过。
- 增加无输入帧复制、移出行后的相邻行焦点、目录检查单飞 / 缓存 / 迟到结果和重新选择同一目录的回归。新增离屏测试要求 renderer 初始化成功，不用跳过分支掩盖失败。
- 导出目录元数据查询已移出启动与 UI 绘制路径。用可控的未完成检查通道验证绘制可继续、不会重复启动查询；没有人为断开真实 NFS / SMB 挂载。

### 补测结论与仍未覆盖的边界

- 更早的粘贴自动化曾观察到两份落盘文件，原因仍未定位；补测已验证一次 `⌘V` 只新增 1 个 PNG，并且与输入测试图逐字节一致。没有据此改动粘贴语义。
- **选择器重加、实际文件 / 文件夹拖放、实际全局快捷键三项均已补齐**：用户允许前台验收并手动授予辅助功能权限后，在未注入驱动的最终包中完成上述闭环。选择器使用真实原生面板；拖放由独立原生来源发起，目标队列实际增加；快捷键从另一前台应用经全局 HID 路径触发。
- 较早的后台事件注入未完成选择器最终选中、拖放目标入队及快捷键 overlay；这些仅作为历史工具尝试，不再代表当前验收状态，也没有据此认定产品缺陷或改动产品代码。发送回执、源侧拖拽结束和逻辑单测均未被用作本次实际输入通过的替代证据。
- 末尾滚动通过的是**进程内 AppKit 驱动的原生窗口检查**，不是物理触控板验收。深色已查看受控 AppKit 实例及本次未注入最终包，但仍未验证系统主题实时切换；只传深色启动参数的较早尝试不计为通过。最小窗口已检查约束、主要控件和可见行移出，但不保证狭小视口中所有行内容始终完整。
- 先前锁屏期间 AX 窗口树为空 / 窗口截图超时，不算应用故障；用户解锁后已继续上述补测。初次续测实例因一小时后台任务时限停止，不算应用崩溃。全部隔离实例、私密截图和剪贴板备份均已清理，剪贴板已验证恢复。
- 各次只读屏幕检查均为 1×；前台补测观察过 2560 × 1440 和 1920 × 1080 的逻辑尺寸。较早只读枚举 104 个显示模式未找到 2× 模式，Retina / HiDPI 真机覆盖仍受设备条件阻塞；未通过自动化修改全局显示或外观设置。
- 产物是本地候选 `.app` / DMG，仍为 ad-hoc 签名，未公证、未正式发布；没有执行 git commit / push、合并或打 tag。

## M4 做了什么（2026-12-29）

Kelvin：「再添加一个是否截屏快捷键设置与截屏是否直接复制到剪切板就可以发版了」。

### 设置卡片里的两个开关

设置卡片最下面（「导出到」那行下面的分隔线之后）多了一行两个 `ui.switch`，状态存在 `AnyPicApp` 的 `shot_shortcut_enabled` / `shot_copy_to_clipboard` 两个布尔值里：

- **「启用截图快捷键」**（默认 **开**），旁边灰色小字标出快捷键 **⌥⌘S**（`SHOT_SHORTCUT_TEXT = "mod-alt-s"`，固定，不能改键）。
  - **开**：`main()` 在 `cpui::run` 之前调用 `apply_shot_shortcut(open_shot_shortcut)` 注册全局热键（`cpui-desktop` 的 `GlobalShortcuts::new(APP_ID)` + `register(shot_shortcut, "AnyPic 截图")`，macOS 上是 Carbon hot key）——和 M2/M3 一样。
  - **关**：**根本不向系统要热键**——启动时若存的是关，`apply_shot_shortcut` 直接返回，`GlobalShortcuts::new` 都不会调用（不是先注册再注销）。运行中点开关关掉 → `release_shot_shortcut()`：`shortcuts.unregister(shot_shortcut)` 后把 `GlobalShortcuts` 一起 drop（事件处理器也移除），正在排队的 `hotkey_pending` 清掉；此后 ⌥⌘S 不再触发。
  - 主窗口右上角「截图」按钮始终可用（和快捷键走同一条 `start_capture`），overlay、Esc / 右键取消、拖拽保存都不变。
  - 快捷键关着时，界面文案不提快捷键：主标题下的小字变成「拖入、粘贴（⌘V）或截图图片，压小一点再导出。支持 JPEG / PNG。」（没有「截图（⌥⌘S）」），空队列的提示变成「… · 粘贴 ⌘V · 点「截图」 · 单批最多 500 张」（没有 ⌥⌘S），「截图」按钮的悬停提示只有「框选截图」。开关本身旁边仍标着 ⌥⌘S（它就是「这个开关管哪个键」）。
  - 再打开 → 再注册。注册失败（被占用 `Error::Taken`、不支持、不可用）→ 开关退回关，底部 Warn：「全局快捷键 ⌥⌘S 注册失败（…），请用「截图」按钮。」/「全局快捷键不可用（…），请用「截图」按钮。」。**启动时**被拒的这一下不写盘（文件里仍是「开」，下次启动再试，见下）；运行中点了开关被拒 → 开关退回关后照常存盘（此时存的就是「关」，和点之前文件里的值一样）。
  - **真机验证时抓到的坑**：帧（`main_ui`）里注册的新 `GlobalShortcuts` 必须先 `wake_with(ui.waker())`。`App::update` 里原来每轮都 `wake_with(app.waker())`，但 CPUI 画一帧不会跑 `update`——点开关打开快捷键后新的热键对象没拿到 waker，按 ⌥⌘S 事件进了它的 inbox 却没人唤醒 app 去读（要等别的事件把 app 叫醒才会补触发）。现在开关的点击走 `shot_shortcut_switched(open, ui.waker())`：`apply_shot_shortcut` → 若持有热键则立刻 `wake_with` → `save_prefs`；回归测试 `turning_the_shortcut_switch_on_hands_the_new_hot_key_the_waker_at_once`（`FakeHotKey` 记录 `wake`）。
- **「截图后复制到剪贴板」**（默认 **开**）。
  - **开**：overlay 保存成功后 `copy_screenshot(saved.png.clone())` → `ClipboardImage::from_png(PNG 字节)`（就是刚写到磁盘的那份 PNG，`capture::SavedShot` 现在带回 `png: Vec<u8>`）→ 放进 `pending_copy`，下一帧 `main_ui` 开头 `ui.copy_image(image)` 写到系统剪贴板——和每行「复制」按钮同一条 `pending_copy` 路径（`public.png`，同时带 `public.tiff`）。提示变成「已截图 400 × 260 px · 已加入队列（shot-…png） · 已复制到剪贴板」；`from_png` 拒绝（不该发生）→ Warn「已截图 … · 已加入队列（…） · 复制到剪贴板失败：PNG 数据无效」。
  - **关**：只存文件 + 入队，`copy_screenshot` 返回 `None`，`pending_copy` 不动，**不碰剪贴板**；提示没有「已复制到剪贴板」那一段。
  - 截图入队那一步失败（重复路径等）时不发提示，也不复制。

### 持久化（`src/prefs.rs`，新文件）

- **位置**：`prefs::default_path()` —— macOS：`~/Library/Application Support/AnyPic/settings.json`；Windows：`%APPDATA%\AnyPic\settings.json`；其他（Linux / BSD…）：`$XDG_CONFIG_HOME/anypic/settings.json`，`XDG_CONFIG_HOME` 没设或为空时 `~/.config/anypic/settings.json`。`HOME` 之类取不到 → `None`，这时两个开关只在内存里（不读不写）。
- **格式**（纯手写 JSON 读写，`std` only，**没有新增依赖**）：

  ```json
  {
    "shot_shortcut": true,
    "shot_copy_to_clipboard": true
  }
  ```

  键是蛇形；值必须是 JSON 字面量 `true` / `false`。未知键跳过（嵌套对象 / 数组 / 数字 / 转义字符串 / `\uXXXX` 代理对都按 JSON 语法跳过）；缺的键保留默认值；重复键后者生效；文件开头的 BOM 容忍；尾随垃圾 → 整个文件算坏。
- **读**：`main()` 里 `AnyPicApp::with_prefs(prefs::default_path())`（`prefs::load` = 读文本 → `parse` → 失败用 `Prefs::default()`）。**没有文件 / 读不了 / 不是这个形状（坏 JSON、值不是布尔…）→ 默认值：两个都开。** `with_prefs` 只设字段，不写盘——所以对着一份 v1 的或空的文件启动不会改动它，默认开着就照常注册热键。
- **写**：只在开关被点（`.changed()`）时 `save_prefs()` → `prefs::save`：先写 `settings.json.tmp` 再 `rename` 覆盖（写到一半崩了旧文件还在），父目录不存在就建。写失败 → Warn「设置保存失败：…」，开关本次运行照常生效。
- **启动时注册失败不写盘**：存的「开」但系统拒绝注册时，窗口里的开关退回关并给提示，但文件里仍是 `true`——下次启动再试（不会因为一次被占用就把用户的开着设置改成关）。
- **和 v1 版 AnyPic 共用同一个文件**：旧版 `/Applications/AnyPic.app` 的设置就在 `~/Library/Application Support/AnyPic/settings.json`（`format` / `quality` / `presets` / `screenshotShortcut: "Cmd+1"` …共 1001 字节）。所以 `save` 不是拿两字段对象盖掉它：`prefs::merged(existing, prefs)` 把现有 JSON 对象的**其它成员原样写回**（`Member { key, raw_key, raw_value }` 记下每个成员的原文切片），只替换 / 追加 `shot_shortcut`、`shot_copy_to_clipboard` 两个成员；现有文件不是可解析的对象或只有我们的两个键时才写纯两字段对象。v1 用 Go `encoding/json` 的 `json.Unmarshal` 读，未知字段忽略，两个键对 v1 无影响——真机上 `diff` 过：v1 的 18 个顶层成员（含 3 个预设的嵌套对象）原文不变，只在 `"activePreset": ""` 那行后多一个逗号和两行开关、文件末尾多一个换行。v1 自己保存设置时按它的 struct 整个重写，会把这两个键丢掉 → v2 下次启动回到默认（都开）；v1 退役后这个注意事项就没了。
- **热键跟随开关**：`apply_shot_shortcut` 在开且未持有时问系统要（`open_shot_shortcut`），成功后存进 `shortcuts: Option<Box<dyn HotKey>>`；关时 `release_shot_shortcut`。`HotKey` trait（`wake_with` / `events` / `unregister`）把系统热键抽象出来，单测里用 `FakeHotKey`（记录 `wake` / `unregister …`）和闭包 opener 就能测「关着不问系统」「开着注册一次」「关了注销并丢掉等待中的按键」「失败退回关」。

### 代码位置

- `src/prefs.rs`（新，~750 行含测试）：`Prefs`（默认两个都 `true`）、`default_path` / `path_in`、`load` / `save` / `to_json` / `parse` / `merged`、手写 JSON 游标 `Json`（字符串含 `\uXXXX` 代理对、数字文法、`skip_value`）、`Member` / `members`；12 个单测。
- `src/capture.rs`：`SavedShot.png` 从 `png_bytes: usize` 改成 `png: Vec<u8>`（`save_crop` 把编码好的字节带回来；测试断言落盘文件与它逐字节相等）。
- `src/main.rs`：`HotKey` trait + `open_shot_shortcut`、`AnyPicApp` 的 `shot_shortcut_enabled` / `shot_copy_to_clipboard` / `prefs_path` / `shortcuts: Option<Box<dyn HotKey>>`、`with_prefs` / `prefs` / `save_prefs` / `apply_shot_shortcut` / `shot_shortcut_switched` / `release_shot_shortcut` / `copy_screenshot` / `header_hint` / `shot_button_tooltip` / `empty_hint` / `saved_shot_notice`；设置卡片里两个 `.switch`；`main()` 读 `with_prefs(default_path)` 再 `apply_shot_shortcut`；7 个新单测。
- `Cargo.toml`：版本 **0.5.0**，description 更新。
- 截图：`screens/08-m4-settings.png`（两个开关都开、设置行的 ⌥⌘S、队列里压缩结果 + 一张刚截的图、底部提示「… · 已复制到剪贴板」）。

## M3 做了什么（2026-12-29）

Kelvin：「截完屏可以在列表中显示出来，不然不知道截的是什么」。队列每行左边多一张原图的缩略图。

### 每行的缩略图

- **位置与尺寸**：每行最左边一张 **64 × 48 pt** 的圆角缩略图（圆角 6 pt），右边照旧是文件名 + 原大小 + 状态 / 结果。行高 `ROW_HEIGHT = 64`（48 + 上下各 8）；列表仍是虚拟列表（`ui.list(n).row_height(64)`），只构建可见行，行高只改这一个数。
- **画法**：`src/thumb.rs` 把原图渲染成 **128 × 96** 的 RGBA `cpui::Bitmap`（`Bitmap::from_rgba`，48 KiB）交给 `ui.image(&bitmap).size(64, 48)`。2× 屏上正好一个位图像素对一个设备像素；1× 屏上 CPUI 第一次绘制时把它平均到 64 × 48 并缓存。CPUI 的 image 控件不能裁圆角，所以圆角是在位图的 alpha 通道里乘一个抗锯齿的圆角矩形遮罩（`round_corners`：半径 12 位图像素，边缘 1 像素覆盖过渡；只动四角，直边和中间不变）。
- **居中裁切**：缩略图是 4:3，原图比例不同时取居中的最大 4:3 矩形（`center_crop`：宽图裁左右、高图裁上下、正好 4:3 用全图；整数交叉相乘比较比例，不丢精度），**不拉伸**。所以宽截图 / 竖拍照片在缩略图里是中间那一块。
- **缩放**：裁切 → 若裁切后的宽或高 ≥ 位图对应尺寸的 4 倍（宽 ≥ 512 或高 ≥ 384），先 `imageops::thumbnail`（整数盒平均）到 512 × 384 再用 Lanczos-3 缩到 128 × 96；小图直接 Lanczos-3。盒平均那一遍是整数运算，省掉 6 瓣 Lanczos 扫 1200 万像素的几百毫秒，肉眼看不出差别（`render_box_averages_large_pictures_before_lanczos` 测了纯色分区仍保持颜色、边界不串色）。小于 128 × 96 的图会放大；透明 PNG 保留透明。
- **缩略图永远是原图的样子**：加图时由原文件渲染一次，存进 `Item`（`Thumb::Ready(Bitmap)`），压缩、导出、改设置、悬停都不重画、不重读文件。真机上压缩前后 / 导出前后缩略图区域逐像素相同（见验证）。
- **所有来源都有**：对话框、拖入、⌘V 粘贴、截图、命令行参数全部走 `add_paths`，每个新条目拿一个自增 `id`，并把自己的 `(id, path)` 放进 `thumb_queue`。

### 加载时机与线程

- 新加的行先显示**浅灰圆角方块**（主题 `muted` 色，64 × 48，圆角 6）——`Thumb::Pending`。UI 线程只排一个 `(id, path)`，绝不在绘制时解码。
- **后台线程池**（`thumb::Pool`，`src/thumb.rs`）：和压缩线程同一个 channel + waker 模式。2 个 worker（`WORKERS = 2`：批次能并行推进，又不会同时把两张整图解码进内存）；每个 worker 从 `Receiver<Job>` 取任务（`Arc<Mutex<Receiver>>`，锁只在 `recv` 时持有，解码时不持锁）→ `load(path)`（读文件、按内容嗅探 JPEG / PNG、`image::load_from_memory_with_format` 解码、`render`）→ 把 `Done { id, bitmap: Option<Bitmap> }` 发回 → `waker.wake()`。
- 线程池**第一次有任务时才启动**（`pump_thumbnails` 里 `get_or_insert_with`），所以不选图时启动不变慢、也不多开线程。
- `App::update` 里 `drain_thumbs()` 用 `try_recv` 收结果，按 `id` 找回条目写进 `item.thumb`。**`main_ui` 里也调用一次 `pump_thumbnails(ui.waker())`**：CPUI 的帧（`RedrawRequested`）画完不会跑 `App::update`，一帧里新加的行（粘贴、拖入、对话框、截图）如果等到下一次 update 才提交任务，占位方块会一直挂着直到别的事件把 app 叫醒——真机验证时 ⌘V 粘贴就卡在占位上，补上这一句并加了回归测试 `a_frame_hands_new_rows_to_the_thumbnail_workers`（离屏 `Context::frame` 画一帧、不调 update，任务必须已经交给 worker；去掉这一句测试就失败）。
- **清空队列**（`clear_queue`）：`thumb_epoch` 原子计数 +1，并清掉 `thumb_queue`。worker 解码前后各看一次 epoch，旧 epoch 的任务直接丢掉、不发结果；迟到的结果按 `id` 找不到行也丢掉。重新加图是新的 id，不会张冠李戴。
- **解码失败**（坏文件、非 JPEG / PNG、读不到）：`load` 返回 `None`，从不让线程 panic——行显示**文件图标**（`Thumb::Failed`：同样的浅灰圆角方块，中间一个 22 pt 的 `IconName::FileImage`，悬停提示「无法生成缩略图：文件不是可解码的 JPEG / PNG 图片」）。worker 若意外全部退出，`drain_thumbs` 把还在 Pending 的行改成 Failed，不会有永远的占位。坏文件照样进队列，点压缩时照常报「不是 JPEG / PNG」。
- **内存**：每张图只留 128 × 96 的位图 = 48 KiB；500 张 ≈ 24 MB。解码时的整图是临时的（worker 解完就丢），同时最多 2 张在解。
- **500 张**：位图缓存在条目里，滚动、压缩都不重新解码缩略图（见验证的 500 张实测）。

### 代码位置

- `src/thumb.rs`（新）：`center_crop`、`render` / `render_pixels`、`round_corners`、`load` / `from_bytes`、`Pool`（`start` / `submit` / `try_recv`）以及 12 个单测；不依赖 UI。
- `src/main.rs`：`Thumb` 枚举、`Item` 的 `id` 与 `thumb`、`thumb_queue` / `thumb_epoch` / `thumb_workers` / `next_id`、`pump_thumbnails` / `drain_thumbs`、`item_row` 开头调用 `item_thumb`、`ROW_HEIGHT`；`Cargo.toml` 版本升到 0.4.0（M4 为 0.5.0，M5 为 0.6.0）。
- 截图：`screens/06-m3-thumbnails.png`（5 行：照片、宽图、坏文件、截图、粘贴）、`screens/07-m3-compressed.png`（同一批压缩后，缩略图不变）。

## M2 做了什么

### 剪贴板

**复制压缩结果**（`src/clipboard.rs` + `main.rs` 的 `start_copy` / `drain_copy`）

- 每行压缩完成（`Status::Done`）后，行尾是「复制」小按钮（和「导出」按钮同款描边小按钮）。点击后在后台线程把结果变成 PNG：
  - 结果是 **PNG** → 字节原样使用（不重新编码，`output.bytes` 就是无损 PNG）；
  - 结果是 **JPEG** → `image::load_from_memory` 解码，再用 `image::codecs::png::PngEncoder`（`CompressionType::Fast` + `FilterType::Adaptive`）编码成 PNG。PNG 无损，所以剪贴板拿到的像素和解码后的 JPEG 逐像素相同（不会二次有损）。
- 线程把 `ClipboardImage::from_png(png)` 发回 UI 线程，`drain_copy()` 取回后 `ui.copy_image(image)`（CPUI 在帧末写入系统剪贴板，类型 `public.png`，同时带 `public.tiff`）。
- 提示：「已复制压缩结果 · 原 488.6 KB → 388.9 KB」（原 = 输入文件大小，→ = 压缩结果大小）。失败：「复制失败：…」。
- 没有做 ⌘C（任务书是「每行「复制」小按钮（或 ⌘C）」二选一，这里选了按钮）。

**粘贴入队**（`paste_from_clipboard`）

- 主窗口里按 **⌘V**（`ui.shortcut_pressed(Shortcut::command('v'))`）→ `ui.clipboard_image()`（CPUI 只在用户粘贴动作时读剪贴板）。
- 有图 → 存到 `~/Pictures/AnyPic/paste-YYYYMMDD-HHMMSS.png`（目录不存在就建；同一秒再粘一次 → `-2`、`-3`…，最多 9999；`OpenOptions::create_new` 保证不覆盖已有文件）→ 用和拖入同一个 `add_paths` 加入队列 → 提示「已粘贴剪贴板图片 · 640 × 480 px → ~/Pictures/AnyPic/paste-20261227-205141.png」。
- 剪贴板里没有图 → 「剪贴板里没有图片」。正在压缩 / 导出时按 ⌘V → 「正在压缩 / 导出，完成后再添加新的图片。」（和拖入一致）。
- 剪贴板数据必须以 PNG 签名开头（CPUI 的 `ClipboardImage` 只认 PNG）；保存失败 → 「粘贴失败：…」。
- 粘贴进来的图与其它 PNG 完全一样：进队列、压缩（PNG 无损重编码，没压小则保留原字节）、导出。

### 截图

- **入口**：主窗口右上角「截图」副按钮（在「添加图片…」左边；压缩 / 导出 / 正在截图时置灰），或全局快捷键 **⌥⌘S**（`Shortcut::parse("mod-alt-s")` = Command+Alt+S）。两者走同一条路 `start_capture`：
  1. `ui.hide_window()` 隐藏主窗口（当帧结束才生效）；
  2. 后台线程等 180 ms（`HIDE_SETTLE`，等窗口真的离开屏幕）→ `/usr/sbin/screencapture -x -D 1 -t png <临时文件>` 截主显示器 → 读 PNG、删临时文件 → `cpui::Bitmap::from_png`；
  3. 线程 `wake()` 后在 `update()` 里收到结果 → 打开 overlay 窗口。
- **全局快捷键**：`cpui-desktop` 的 `GlobalShortcuts`（macOS 是 Carbon hot key，不需要辅助功能权限）。`main()` 里 `GlobalShortcuts::new(APP_ID)` + `register(shot_shortcut, "AnyPic 截图")`；`App::update` 里 `shortcuts.wake_with(app.waker())` + 读 `shortcuts.events()`。按下 → 记 `hotkey_pending`，把主窗口 `show_window` + `focus_window`（隐藏 / 最小化时先回来），下一帧主窗口的 `main_ui` 跑同一个 `start_capture`。注册失败（被别的程序占用等）或不可用时，窗口底部显示 Warn：「全局快捷键 ⌥⌘S 注册失败（…），请用「截图」按钮。」/「全局快捷键不可用（…），请用「截图」按钮。」，「截图」按钮照常可用。正在压缩 / 导出时按热键 → 「正在压缩 / 导出，完成后再截图。」；overlay 已开着时忽略。
- **overlay 窗口**：`Options::new("AnyPic 截图").size(屏宽, 屏高).position(屏 x, 屏 y).resizable(false).decorations(false).always_on_top(true).skip_taskbar(true).focused(true)`，`open_window` 之后 `app.focus_window(overlay_window())` 激活 app 并让 overlay 成为 key window（⌘H 隐藏过 app、或热键在别的 app 前按下时，Esc 也能马上送到 overlay）。
  - `always_on_top(true)` 只到 floating level（3），盖不住菜单栏（24）和 Dock（20）。`overlay_ui` 每帧第一次画的时候用 objc2 对 NSWindow 发 `setLevel: 1000isize`（`ui.window_handle()` → `ns_view` → `msg_send![view, window]` → `msg_send![window, setLevel: 1000isize]`），到 `NSScreenSaverWindowLevel`。这是全项目唯一一处平台相关代码（`raise_overlay_window`，`#[cfg(target_os = "macos")]`，其他平台返回 false）。
- **交互**（`overlay_ui` + `paint_overlay`，几何在 `src/selection.rs`）：底图是截屏位图；选区外压暗（`DIM_ALPHA 0.45`）；选区 2 px 白边 + 1 px 深色外沿；跟随鼠标的尺寸胶囊（`{w} × {h}`）；顶部提示胶囊「拖拽框选 · Esc / 右键取消」。
  - 按下（`input.pressed`，指针位置经 `clamp`）开始拖，`input.pointer` 跟随，松开（`input.released`）时结算：`LogicalRect::from_drag(start, current, (窗口逻辑宽, 高))`（最小拖动 2 逻辑 px，任何方向都规范化）→ `to_pixel_rect(selection, (窗口逻辑宽, 高), 截屏像素尺寸)`：按 `px = 逻辑 × (图像宽 / 窗口宽)` 取整（左上 floor、右下 ceil），夹在图像内；Retina 上就是 ×2。
  - `capture::save_crop`：按 `PixelRect` 把整屏 RGBA 裁出来 → `cpui_render::png::encode` 编成 PNG → `~/Pictures/AnyPic/shot-YYYYMMDD-HHMMSS.png`（同秒 `-2`…，不覆盖）→ 关 overlay → 主窗口回来 → 加入队列 → 提示「已截图 420 × 300 px · 已加入队列（shot-20261227-201520.png）」（尺寸是物理像素）。
  - 取消：Esc（`ui.key_pressed(Key::Escape)`）、右键（`input.secondary`）、系统取消（`input.cancel`）→ 不保存 →「已取消截图。」；拖动太短 / 选区为 0 →「选区太小，已取消截图。」；保存失败 →「保存截图失败：…」。
- **从 spike 带过来的坑，都处理了**：
  - `ui.hide_window()` 当帧结束才生效 → 截屏线程先等 180 ms；
  - `always_on_top(true)` 只到 floating level → objc2 `setLevel: 1000isize`；
  - CPUI 的 `Input` 一帧可能跑多 pass、`pressed / released / keys` 在 pass 间会被清空 → overlay 状态机幂等：结算只在一个地方，`overlay.ended` 标记只处理一次，拖拽状态都在 `OverlayState` 里，重绘多少个 pass 结果都一样；
  - 截屏用 `/usr/sbin/screencapture -x -D 1 -t png`（macOS 15 上 `CGDisplayCreateImage` 已废弃；`-x` 关声，`-D 1` 主显示器，`-t png`）。
- **保存位置**：截图和粘贴都存 `~/Pictures/AnyPic/`（`$HOME/Pictures/AnyPic`，不存在就建）。时间戳用 `/bin/date +%Y%m%d-%H%M%S`（拿不到合法格式时退回 Unix 秒）。

### .app 打包

见上面「构建、运行与打包」：`scripts/bundle.sh` → `dist/AnyPic.app`（`Contents/MacOS/anypic`、`Contents/Info.plist`、`Contents/PkgInfo`、`Contents/Resources/AppIcon.icns`、`Contents/_CodeSignature/CodeResources`）+ ad-hoc 签名 + `dist/AnyPic-<version>.dmg`（M2 时是 `AnyPic-0.3.0.dmg`，M3 是 `AnyPic-0.4.0.dmg`，M4 是 `AnyPic-0.5.0.dmg`，M5 是 `AnyPic-0.6.0.dmg`；里面有 `AnyPic.app` 和 `/Applications` 链接）。

## M1 已经做好的（仍然有效）

### 主窗口

- **队列列表**：每行最左边是原图的 64 × 48 缩略图（M3，见上），右边是文件名 + 原大小；压缩完成后行内更新为 `→ 新大小 · 省了 %`，并按情况附带小标签：
  - `800×533` 等：缩放后的实际尺寸；
  - `透明 → PNG`：选了 JPG，但图片带透明，自动改存 PNG；
  - `未压小`：重新编码没有比原图小，保留原图字节不动；
  - `未达目标`：开了目标体积但压不到（JPEG 质量 30 仍超；PNG 无损无法调质量）；
  - `已导出` / `导出失败`：导出结果。
  - **没有 Q 标签**。把鼠标停在 `→ 新大小 · 省了 %` 上才显示质量与 SSIM：
    - 正常：「自动质量 Q82 · SSIM 0.982」；
    - 目标体积把质量压低了：「质量 Q42（按目标体积从自动质量 Q44 下调）· SSIM 0.979」。
  - 完成的行尾有「复制」小按钮（M2）。
- **添加图片**：右上角「添加图片…」（系统文件对话框，可多选）；把文件 / 文件夹拖进窗口（文件夹递归展开，单批最多 500 张，自动去重，不支持的文件跳过并汇总提示）；**⌘V 粘贴剪贴板图片**（M2）；**截图**（M2，按钮或 ⌥⌘S）；或启动时把文件 / 文件夹作为命令行参数传入（同样展开、去重）。
- **设置区**（没有「质量」滑杆）：
  - 输出格式：自动 / JPG / PNG / WebP（WebP 置灰，标注「WebP（暂不支持）」——M2 收窄后不做）；
  - 缩放：不缩放 / 长边 3840 / 2560 / 1920 / 1600 / 1280 / 800（Lanczos，只缩不放，小图不会被放大）；
  - 目标体积：关 / 500 KB / 1 MB / 2 MB（KiB，即 500×1024 字节等；上限约束，见下文）；
  - 导出到：原图旁（文件名加 `-anypic`）/ 指定文件夹（系统文件夹选择框）。
  - 格式提示文案随选择变化：
    - 自动：「自动：JPG 保持 JPG，PNG 保持 PNG；JPG 自动选质量（SSIM ≥ 0.98 的最低质量），PNG 无损。」
    - JPG：「选 JPG 时，带透明的图片自动改存 PNG（不铺底色）；JPG 自动选质量（SSIM ≥ 0.98）。」
    - PNG：「PNG 为无损重编码，不涉及质量；目标体积只能检查是否达标。」
  - 改了任何设置，已有结果会重置为「待压缩」，主按钮回到「压缩」。
- **主按钮**：「压缩」→ 压缩全部 → 全部跑完（含失败）后变成「导出」。

### 自动质量（JPEG）

每张 JPEG 输出的质量在 **30–92** 之间自动选：取 **SSIM(送进编码器的像素, 解码回来的输出) ≥ 0.98** 的**最低**质量 —— 省得最多又看不出损失。

- **比较对象**：编码器实际拿到的像素（解码原图，若选了缩放则取缩放后的结果）对比把候选 JPEG 解码回来的 RGB 像素。缩放本身不算压缩损失。
- **SSIM 算法**（`src/ssim.rs`，按旧版 `~/Project/anypic/quality.go` 逐条移植）：
  - Rec. 709 灰度（0.2126 / 0.7152 / 0.0722）；
  - 11×11 高斯窗（σ = 1.5，可分离两遍），边界用镜像（-1→0、n→n-1、-2→1，不重复边缘像素）；
  - C1 = (0.01·L)²，C2 = (0.03·L)²，L = 255；逐像素公式取平均，最后夹到 [0, 1]；
  - 在两张图中较小者的尺寸上比较；长边 > 1024 时先按 `长边=1024` 等比（整数除法，最小 1）用 Lanczos-3 缩小再算。
  - 与旧版的差别：旧版先用 `imaging.Resize` 缩放彩色图再算灰度；这里直接在灰度平面上做 Lanczos-3（省一遍 RGB 缩放和 8 位取整）。≤1024 的图两者逐位一致（见验证）。
- **搜索**（`src/compress.rs` 的 `auto_quality`）：
  1. 先试 Q30：SSIM ≥ 0.98 → 直接用 30（平滑图只编 1 次）；
  2. 否则试 Q92：仍 < 0.98 → 用 92（如实记录 SSIM，例如 0.97）；
  3. 否则在 `[30, 92]` 上二分，不变式「lo 不过、hi 过」，最终 hi 即通过阈值的最低质量（最多再试 6 次）。SSIM 随质量大致单调。
- **性能**：编码器输入只准备一次（工作尺寸的灰度平面 + 高斯模糊后的均值 / 平方均值缓存，`ssim::Prepared`）；每次探测 = 编码 + 解码 + 比较。release 下 1.2 MP 照片约 0.5 s、0.8 MP 截图约 0.1 s、6 MP 照片约 1.5–2.5 s（比固定质量慢，换来逐图最省）。

### 目标体积（上限约束，不是压缩程度）

- 先按自动质量编码；结果 ≤ 目标 → 原样使用，**不会**因为目标宽松而提高质量。
- 结果超了且自动质量 > 30 → 在 `[30, 自动质量]` 里二分找**能塞进目标的最高质量**（与 SSIM 无关的搜索，不参与自动质量判断）；最终 SSIM 按最终字节重新测量，悬停提示会写明「按目标体积从自动质量 Qxx 下调」。
- 自动质量已经是 30 还超，或 Q30 还超 → 返回 Q30 结果并标「未达目标」。
- PNG 无损：目标体积只用来判断是否「未达目标」。

### 压缩流程（`src/compress.rs`，与 UI 无关，可单测）

1. 按文件头判断内容类型（JPEG `FF D8 FF` / PNG 签名），不看扩展名；APNG（`acTL` 块在 `IDAT` 之前）直接报错；其他内容报「不是 JPEG / PNG」。
2. 解码；检测是否真的带透明像素（有 alpha 通道且存在 alpha < 255）。
3. 选输出编码：自动 = 源格式；JPG = JPEG（带透明则改 PNG 并标记）；PNG = PNG。
4. 缩放：长边超过所选值才缩，长边精确等于目标值，等比取整，最小 1 像素。
5. 编码：
   - **JPEG**：`jpeg-encoder`，4:2:0 色度采样 + 优化 Huffman 表。质量按上面「自动质量」选，再按「目标体积」处理。
   - **PNG**：无损重编码（`image` 的 PNG 编码器，Best 压缩）。行滤波器对体积影响很大且因图而异（截图常常 Up 最好，照片常常 None 最好），所以 ≤ 4 MP 的图把 6 种滤波器各编一遍取最小；> 4 MP 只试 None / Sub / Adaptive 三种以控制耗时。PNG 不调质量。
6. **诚实处理**：如果编码结果 ≥ 原文件字节数，就丢弃重编码结果，直接保留原图字节（`kept_original`），行内标「未压小」；导出时写出的就是原图字节的拷贝。保留原图时行内显示的是源尺寸，不带缩放标签。

### 线程模型

- 压缩在后台线程里按队列顺序逐张处理，每完成一张通过 channel 发回 UI 线程并 `wake()`；压缩期间 UI 照常重绘（按钮置灰、行内「压缩中…」、进度条），不会卡住。
- 导出、复制（PNG 编码）、截屏（等 180 ms + `screencapture` + 解码）、缩略图（M3：2 个 worker）也都在后台线程；`App::update` 里用 `try_recv` 收结果。
- 全部运行在纯 Rust 里：解码 `zune-jpeg` / `png`，缩放 `image` 的 Lanczos，PNG 编码 `png` + `flate2`/`miniz_oxide`/`fdeflate`，JPEG 编码 `jpeg-encoder`，SSIM 是自己写的（无额外依赖）。没有 C 依赖。

### 导出

- 文件名：`原名-anypic.扩展名`，扩展名跟实际编码走（PNG→JPG 的转换会导出 `.jpg`）。
- 不覆盖已有文件：目标位置没有 → 新建；已有且字节完全相同（重复导出同一结果）→ 复用；已有但内容不同 → 依次尝试 `-anypic-2`、`-anypic-3`…（最多 9999）。原图永远不会被改。

## M1 没做什么（历史记录）

按 M1 任务书明确不做（M1 全部未实现）：美化、打码、监听文件夹、自动更新、i18n（界面只有中文）、预览对比、HEIC、动图、截图、托盘、预设。

M1 里刻意留白的部分（M2 之后的状态）：

- **WebP 编码 / 解码**：M1 留给 M2，但 2026-12-27 19:49 范围收窄后**不做**；下拉框里「WebP（暂不支持）」置灰，`OutputFormat::Webp` 返回错误。
- **不支持的输入**：GIF、HEIC、BMP、TIFF、WebP 一律按不支持的扩展名忽略或报错；APNG 直接报错（不做动图）。
- **元数据**：重编码会丢掉 EXIF / ICC / XMP；不读取 EXIF 方向（竖拍照片不会自动转正）。保留原图（未压小）时字节原样保留，元数据自然也在。
- **像素格式**：PNG 统一按 8 位 RGB / RGBA 重编码——灰度、16 位、调色板 PNG 会被转成 8 位 RGB(A)（可能因此没压小而被保留原图）。
- **目标体积只对 JPEG 生效**；PNG 无损只能提示「未达目标」；没有「自定义」体积输入。目标体积可以把质量压到 SSIM 0.98 以下（它是上限约束），这时悬停提示会说明。
- **队列操作**：只有「清空」；不能删单张、重试失败项、撤销或拖拽排序。改任一设置会重置全部结果。
- **添加文件夹**：只能靠拖入（文件对话框只能选文件）；「选择文件夹」对话框只用于导出目的地。
- **并行度**：单后台线程顺序处理（500 张以内够用，没有多核并行）。
- **窗口**：不记忆窗口位置 / 大小 / 设置。（.app 包与图标在 M2 补上。）
- **没有独立的 SSIM 标签 / 预览对比**：SSIM 只用于自动质量决策，并在悬停提示里显示。

## M2 没做 / 范围外

按 2026-12-27 19:49 Kelvin 收窄后的范围（只做 JPEG / PNG，主要处理截图），以及任务书明确列出的范围外项：

- 不做 WebP / HEIC / 动图 / 元数据（EXIF、ICC…）；WebP 下拉项仍置灰。
- 不做 i18n（界面只有中文）、预览对比、预设、托盘常驻、开机启动、文件关联、单实例。
- 复制只有每行「复制」按钮，没有 ⌘C 快捷键（二选一）。
- 全局快捷键固定 ⌥⌘S，没有设置界面、不能改键。
- 截图只截主显示器、只能一次性拖拽框选：没有窗口 / 全屏自动识别、没有选区手柄 / 方向键微调、没有放大镜取色、没有标注 / 打码 / 长截图。
- 截图和粘贴的文件直接落在 `~/Pictures/AnyPic/`，没有历史记录界面、没有清理策略。

## M3 没做 / 范围外

- 不做 i18n、预览对比、预设、托盘常驻、开机启动、文件关联、单实例（同 M2，范围外）。
- 缩略图固定 4:3 居中裁切，不能点开看大图、没有悬停放大 / 预览、不能选「完整显示（留白）」；没有缩略图磁盘缓存（每次启动重新解）。
- 缩略图不是可交互控件：没有右键菜单、不能拖缩略图导出。

## M4 没做 / 范围外

- **不能改快捷键**：任务书明确范围外——⌥⌘S 固定，没有录制新组合键的界面，只有开 / 关。
- **只持久化这两个开关**：输出格式 / 缩放 / 目标体积 / 导出到（原图旁 / 指定文件夹）/ 窗口位置大小都不存，每次启动都是默认值。
- 不做 i18n、预览对比、预设、托盘常驻、开机启动、文件关联、单实例（同 M2 / M3，范围外）——**两个实例同时运行时 macOS 允许两边各注册一个 ⌥⌘S，按一次两个实例都会弹 overlay**（见真机验证；单实例不在本期范围）。
- 没有「恢复默认」按钮、没有导入 / 导出设置；设置文件没有版本号字段（两个键本身可缺省，旧文件自然兼容）。

## 验证（2026-12-29，M4，release 构建，macOS 15 / Darwin 24.4，1920×1080 @1x，x86_64）

### 命令与结果

| 命令 | 结果 |
| --- | --- |
| `cargo build --release` | 通过，无警告；`target/release/anypic` = **6,015,608 字节（5.74 MiB）**（M3 是 5,986,664 字节，+28,944 字节） |
| `cargo test` | **106 passed, 0 failed**（compress 26、main 20、thumb 12、prefs 12、ssim 8、selection 8、queue 6、paths 5、clipboard 5、capture 4） |
| `./scripts/bundle.sh` | 通过；`dist/AnyPic.app` 内 `Contents/MacOS/anypic` = 6,080,896 字节（签名后变大）、`Resources/AppIcon.icns` = 1,699,044 字节、`Info.plist` 过 `plutil -lint`（`CFBundleShortVersionString` / `CFBundleVersion` = 0.5.0）；`codesign --verify --strict` = valid（`Identifier=com.anypic.desktop`）；`dist/AnyPic-0.5.0.dmg` = 4,990,798 字节（4.8 MB），sha256 `640f7205…0a1aac` |
| `hdiutil attach -readonly -nobrowse dist/AnyPic-0.5.0.dmg` | 挂载：`AnyPic.app` + `Applications -> /Applications`；卷内 app 的 `codesign --verify --strict` 通过、版本 0.5.0；`hdiutil detach` 正常 |
| `swift scripts/measure_startup.swift "$PWD/target/release/anypic" 9` | 两轮：第一轮 min 281.5 · median **315.9** · max 1,427.5 ms（最大是一次离群）；第二轮 min 308.9 · median **333.9** · max 371.9 ms（M3：median 303.0） |
| `swift scripts/measure_startup.swift "$PWD/dist/AnyPic.app/Contents/MacOS/anypic" 9` | 两轮：第一轮 min 323.2 · median **359.3** · max 445.5 ms；第二轮 min 313.5 · median **334.3** · max 507.0 ms（M3：median 387.7）。启动时多读一次 `settings.json`（1001 字节）和热键注册，量级不变 |
| `ps -o rss= -p <pid>` | 空闲（空队列，bundle 二进制，1 s / 2 s / 4 s 三次）**46,480 KB**；带 3 张图（`screens/06`、`07`、`08`）稳定后 **56,932 KB**（M3：空闲 45,676 KB，3 张 61,084 KB）。缩略图 / 压缩 / 内存代码 M4 没动 |

单测覆盖（M4 新增的 19 个 + 改动项）：

- `prefs::tests`（12，新文件）：
  - `defaults_are_both_switches_on`、`to_json_and_parse_round_trip_every_combination`：4 种组合 round-trip；`to_json` 的文本形状。
  - `save_then_load_round_trips_and_creates_the_folder`：写到不存在的子目录（建目录）、读回一致、再存覆盖、目录里只剩 `settings.json`（没有 `.tmp`）。
  - `missing_or_unreadable_files_give_the_defaults`：没文件、路径是个目录 → 默认。
  - `damaged_json_gives_the_defaults`：24 种坏输入（空、`null`、`[]`、缺 `}`、尾随垃圾、尾逗号、`"false"` 字符串、`0`、`null` 值、`[false]`、单引号、`TRUE`、数组缺括号、`01` 数字…）`parse` 全 `None`，`load` 全默认。
  - `a_missing_switch_keeps_its_default_and_unknown_keys_are_skipped`：只写一个键；未知键各类 JSON 值（含嵌套对象数组、字符串里的 `}`、`-1.5e-3`）跳过；BOM；重复键后者生效。
  - `escaped_keys_are_read_like_plain_ones`：键里的下划线写成 JSON 转义（`shot\u005fshortcut`）照样识别。
  - `a_v1_settings_file_gives_the_defaults`：按 v1 形状（含 `presets` 嵌套对象、数字、字符串）的文件 → 默认。
  - `saving_keeps_the_other_members_of_a_shared_settings_file`：与 v1 文件合并写出——每个 v1 成员的键和原文切片不变、只多两行、整体等于「v1 原文 + 逗号 + 两行」的逐字节预期。
  - `save_writes_the_switches_into_a_shared_file_and_keeps_the_rest`：写进已有 v1 文件 → `load` 读回新开关、v1 字段还在；再存一次是原地替换（各键只出现一次）；`merged` 结果一致。
  - `a_damaged_or_switch_only_file_is_rewritten_clean`：空 / 非 JSON / 数组 / 只有两个开关的旧文件 → 写干净的 `to_json`。
  - `default_path_is_application_support_on_macos`：`HOME` → `~/Library/Application Support/AnyPic/settings.json`，`XDG_CONFIG_HOME` 不影响 macOS，没有 `HOME` → `None`（非 macOS 的 XDG 分支另有一个 `cfg` 掉的测试）。
- `main::tests`（20，新增 7 + 扩展 1）：
  - `switches_are_read_from_the_settings_file_or_default_when_missing_or_damaged`：`with_prefs` 对缺文件 / 坏 JSON / 有值文件 / 只有单键文件的结果。
  - `flipping_a_switch_saves_it_and_the_next_run_reads_it_back`：改开关 + `save_prefs` → 文件内容 → 新 `with_prefs` 读回；路径被目录占住 → Warn「设置保存失败」。
  - `shortcut_switch_off_never_asks_the_system_and_on_again_registers`：存的是关 → 启动 opener 一次都不调；开 → 调一次并持有；持有期间不再问；关 → `unregister ⌥⌘S`、丢掉 `hotkey_pending`；再开但系统拒绝 → 开关退回关 + Warn 含「注册失败」。
  - `turning_the_shortcut_switch_on_hands_the_new_hot_key_the_waker_at_once`：`shot_shortcut_switched` 打开 → `FakeHotKey` 立刻收到一次 `wake` 且开关已存盘；关 → `unregister`、没有多余的 `wake`、存盘为关。
  - `the_real_hot_key_reports_a_refusal_off_the_main_thread`：在测试线程调真的 `open_shot_shortcut` → `Error::Unavailable` 变成 Warn「全局快捷键不可用（…），请用「截图」按钮。」
  - `screenshot_copy_switch_hands_the_png_to_the_clipboard_or_not_at_all`：开（默认）→ `pending_copy` 里是同一张 6×4 PNG、提示以「 · 已复制到剪贴板」结尾；关 → `pending_copy` 为 `None`、提示没有剪贴板字样；坏 PNG → `Some(Err)` + Warn「复制到剪贴板失败：PNG 数据无效」。
  - `hints_name_the_hot_key_only_while_the_shortcut_is_enabled`：`header_hint` / `shot_button_tooltip` / `empty_hint` 开着时含 `⌥⌘S`，关着时既没有键名也没有「快捷键」。
  - `new_app_starts_idle_without_shortcuts_until_main_registers_them` 增加：两个开关默认 `true`、`prefs_path` 为 `None`、`prefs() == Prefs::default()`。
- `capture::tests`：`saves_a_png_that_decodes_to_the_cropped_pixels` 改为断言落盘字节 == `SavedShot.png`。
- M3 的 87 个里其余不变（`clipboard`、`thumb`、`compress`、`ssim`、`selection`、`queue`、`paths` 没改）。

### 真机跑了一遍（M4，0.5.0 的 `dist/AnyPic.app/Contents/MacOS/anypic` + HID 级 CGEvent 键鼠 + `NSPasteboard` 读 PNG 字节）

测试前把用户机器上 v1 版 AnyPic 的 `~/Library/Application Support/AnyPic/settings.json`（1001 字节，`md5 f4ad6826…`）和当前剪贴板文字备份；测完原样恢复（`md5` 与原来一致、剪贴板回到原文），本次生成的 6 张 `shot-20261229-13*.png` 已删。

| 操作 | 观察 / 结果 |
| --- | --- |
| 启动（磁盘上是 v1 的 settings.json，没有两个键） | 窗口两个开关都是**开**（默认值）；`settings.json` md5 不变（启动不写盘）。按 ⌥⌘S → 「AnyPic 截图」1920×1080 overlay 打开（`layer=1000`） |
| 「截图后复制到剪贴板」开（默认）：⌥⌘S → 拖 700,300→1100,560 | 存 `shot-20261229-131153.png`（400×260，37,000 字节）；提示「已截图 400 × 260 px · 已加入队列（shot-20261229-131153.png） · 已复制到剪贴板」；剪贴板类型从 `public.utf8-plain-text` 变成 `public.png, Apple PNG pasteboard type, public.tiff, …`，`pbpng` 取出的 PNG 37,000 字节，sha256 与落盘的 `shot-…131153.png` **完全相同** |
| 点「截图后复制到剪贴板」开关关掉 | 开关变灰；`settings.json` 变成 v1 文件 + `"shot_shortcut": true, "shot_copy_to_clipboard": false`（`diff` 原 v1 文件：只有 `"activePreset": ""` 行多了逗号 + 两行 + 文件末尾换行，其余 18 个成员原文不变） |
| 剪贴板先放文字 `anypic-m4-marker` → ⌥⌘S → 拖 800,400→1040,540 | 存 `shot-20261229-131238.png`（240×140）；提示「已截图 240 × 140 px · 已加入队列（shot-20261229-131238.png）」（没有「已复制到剪贴板」）；剪贴板仍是 `public.utf8-plain-text` / `anypic-m4-marker`，**没被碰** |
| 点「启用截图快捷键」开关关掉 → 按 ⌥⌘S | `settings.json`：`shot_shortcut: false`；只显示主窗口，没有 overlay，日志无新行（热键已注销）。标题下小字变成「拖入、粘贴（⌘V）或截图图片，压小一点再导出。支持 JPEG / PNG。」，空队列提示变成「… · 点「截图」 · 单批最多 500 张」（都不提 ⌥⌘S） |
| 快捷键关着时点右上角「截图」→ 拖 900,500→1120,630 | overlay 正常打开（日志 `capture start`），存 `shot-20261229-131315.png`（220×130）；提示无剪贴板字样、剪贴板仍是 marker（两个开关都关） |
| 退出 → 重启（两个开关都存的是关） | 两个开关都是灰的（记住）；按 ⌥⌘S 无反应（启动**没有注册**，日志空）；`settings.json` md5 启动前后不变；空队列提示仍是「点「截图」」 |
| 重启后点「启用截图快捷键」打开（存盘 `shot_shortcut: true`）→ 立刻按 ⌥⌘S | **第一次测：没反应**（开关已开、存盘也对，但 overlay 没出来）——查出是帧里新注册的 `GlobalShortcuts` 没拿到 waker（见上），修了 `shot_shortcut_switched` 并加单测，重新打包后再测；下面几行都是修后的 |
| 修后重启（存的是：快捷键开、复制关）→ 按 ⌥⌘S | 启动即注册：overlay 打开；Esc 取消 →「已取消截图。」；`settings.json` 不变 |
| 点开关关掉 → 按 ⌥⌘S（无反应）；点开关打开 → 按 ⌥⌘S → 拖 100,200→420,420 | 关 → 存 `false`、只有主窗口、日志无新行；开 → 存 `true`、**立刻** overlay 打开（waker 修复生效）。存 `shot-20261229-131647.png`（320×220）；复制开关还是关的 → 剪贴板仍是 marker、提示无剪贴板字样 |
| 点「截图后复制到剪贴板」再打开 → ⌥⌘S → 拖 300,250→760,520 | `settings.json` 两个都 `true`；存 `shot-20261229-131652.png`（460×270，28,076 字节）；剪贴板 PNG sha256 与文件相同；提示「已截图 460 × 270 px · 已加入队列（shot-20261229-131652.png） · 已复制到剪贴板」 |
| 点「压缩」 | 两张都完成（13.6 KB · 省 42%、17.7 KB · 省 35%），底部「完成 2/2 张 · 50.8 KB → 31.3 KB · 省 38%」——M1–M3 流程不受设置影响 |
| ⌥⌘S → 拖 560,270→1370,455（把设置卡片截下来） | 存 `shot-20261229-131815.png`（810×185，33,337 字节），剪贴板 PNG 与文件相同；主窗口显示：两个开关都蓝、设置行 ⌥⌘S、队列三行（两条压缩结果 + 新截图，缩略图就是那张设置卡片）、底部「已截图 810 × 185 px · 已加入队列（shot-20261229-131815.png） · 已复制到剪贴板」→ **`screens/08-m4-settings.png`** |
| 退出 → 再重启（两个都存 `true`） | 两个开关开着；启动即注册热键：按 ⌥⌘S 打开 overlay，Esc 取消；`settings.json` 不变 |
| 再开一个实例（第一个实例持有 ⌥⌘S） | macOS 的 Carbon 热键按进程注册：第二个实例也注册成功（开关开着、没有报错提示）；此时按 ⌥⌘S，**两个实例都打开了 overlay**（各 1920×1080）——这是真的双实例现象，M2 已知问题里记过「第二个实例也能注册同一个 hot key」；单实例在范围外 |

**关于「注册失败退回关」**：单测（`shortcut_switch_off_never_asks_the_system_and_on_again_registers`、`the_real_hot_key_reports_a_refusal_off_the_main_thread`）覆盖了拒绝 → 提示 + 开关退回关；真机上跨进程占不住这个 Carbon 热键（macOS 不报 `Taken`），所以这一条没有跨进程的画面验证。

## 验证（2026-12-29，M3，release 构建，macOS 15 / Darwin 24.4，1920×1080 @1x，x86_64）

### 命令与结果

| 命令 | 结果 |
| --- | --- |
| `cargo build --release` | 通过，无警告；`target/release/anypic` = **5,986,664 字节（5.71 MiB）**（M2 是 5,887,968 字节，+98,696 字节） |
| `cargo test` | **87 passed, 0 failed**（compress 26、main 13、thumb 12、ssim 8、selection 8、queue 6、paths 5、clipboard 5、capture 4） |
| `./scripts/bundle.sh` | 通过；`dist/AnyPic.app` 内 `Contents/MacOS/anypic` = 6,051,728 字节（签名后变大）、`Resources/AppIcon.icns` = 1,699,044 字节、`Info.plist` 过 `plutil -lint`（`CFBundleShortVersionString` / `CFBundleVersion` = 0.4.0）；`codesign --verify --strict` = valid（`Identifier=com.anypic.desktop`）；`dist/AnyPic-0.4.0.dmg` = 4,974,873 字节（4.7 MB） |
| `hdiutil attach -nobrowse -readonly dist/AnyPic-0.4.0.dmg` | 挂载：`AnyPic.app` + `Applications -> /Applications`；卷内 app 的 `codesign --verify --strict` 通过、版本 0.4.0；`hdiutil detach` 正常 |
| `swift scripts/measure_startup.swift "$PWD/target/release/anypic" 9` | 9 次：**min 295.8 · median 303.0 · max 317.4 ms**（刚构建完的第一轮 7 次里首次冷启动 1,615.5 ms、其余 298–401 ms；缩略图线程池第一次加图才启动，空启动不变） |
| `swift scripts/measure_startup.swift "$PWD/dist/AnyPic.app/Contents/MacOS/anypic" 9` | 9 次：**min 321.7 · median 387.7 · max 539.3 ms**（第一轮 7 次：min 308.5 · median 332.2 · max 953.4 ms） |
| `ps -o rss= -p <pid>` | 空闲（空队列、release 二进制）**45,676 KB**；坏文件 1 张 45,248 KB；3 张图（1600×1200 JPEG + 900×1200 JPEG + 1600×1000 PNG）缩略图加载后 61,084 KB（位图本身只占 3 × 48 KiB，多出的约 15 MB 是解码整图时的临时缓冲被分配器留着）；500 张 640×480 JPEG（7.8 MB）加载中：0.6 s 55.7 MB → 1.0 s 59.9 MB → 2.0 s 70.3 MB → 3.0 s **80.2 MB** → 4.0 s 80.2 MB，之后不变（位图 500 × 48 KiB ≈ 24 MB）；加载中 CPU ~200%（2 个缩略图 worker 各占一核）、线程 8 个，完成后 CPU 0、线程 6 个 |

单测覆盖（M3 新增的 16 个 + 相关项）：

- `thumb::tests`（12，新文件）：
  - `center_crop_matches_the_tile_aspect_and_is_centred`：1600×1200、64×48 用全图；2560×1600 宽图只裁左右（y=0、高度全留、水平居中）；3000×4000 竖图只裁上下；100×100 方图 → (0, 12, 100, 75)；裁切比例与 4:3 误差 < 0.001。
  - `center_crop_refuses_empty_pictures`：1×1 → 全图；任一维为 0 → `None`。
  - `render_makes_a_128x96_bitmap_with_rounded_corners`：400×300 四色象限 → 128×96；四角 alpha 0、边 ≥ 253、(3,3) 是半透明过渡。
  - `render_center_crops_a_wide_picture_instead_of_squashing_it`：1000×400 三等分（蓝绿红）→ 缩略图 (8,48) 蓝、(64,48) 绿、(120,48) 红——左右各被裁掉、中间在正中，不是压扁。
  - `render_keeps_transparency_and_scales_small_pictures_up`：32×24 带透明 → 放大到 128×96，透明保留。
  - `render_accepts_rgb_pictures_too`：300×200 RGB 也出 128×96。
  - `render_box_averages_large_pictures_before_lanczos`：1024×768 左右两半 → 两边颜色纯、交界不串色。
  - `round_corners_touches_only_the_corners`：128×96、r=12：四角 0、边和中间 255、(3,3) 半透明且四角对称。
  - `round_corners_keeps_partial_alpha_and_clamps_the_radius`：已有的半透明（128）保留；半径大于一半时夹到一半；半径 0 / 长度不对时原样不动。
  - `bad_files_give_none_instead_of_panicking`：空文件、文本、JPEG 魔数后接垃圾、PNG 签名后接垃圾、GIF、0×0、后缀 `.jpg` 的文本、不存在的文件 → 全 `None`，不 panic。
  - `load_reads_png_and_jpeg_files`：200×150 PNG、320×240 JPEG、后缀是 `.jpg` 的 PNG 都出 128×96（按内容不按扩展名）。
  - `pool_returns_results_by_id_and_skips_stale_jobs`：epoch +1 后旧任务被跳过、不返回；新任务按 id 返回 128×96；不存在的文件返回 `None`；没有多余结果。
- `main::tests`（13，新增 4）：
  - `row_height_leaves_room_around_the_thumbnail`：`ROW_HEIGHT == thumb::HEIGHT + 16`；`WIDTH ≤ 64`、`HEIGHT ≤ 48`、`BITMAP_W ≤ 128`、`BITMAP_H ≤ 96`。
  - `add_paths_queues_a_thumbnail_job_per_new_item`：加 2 个文件 → id 1、2 各一个 `(id, path)` 任务；重复添加不重复排；`clear_queue` 清空任务并把 epoch +1。
  - `thumbnails_load_on_workers_and_survive_compression`：好文件 → `Ready`（128×96），坏文件 → `Failed`；压缩到 `Done` 后缩略图状态不变；改设置重置状态也不动缩略图。
  - `a_frame_hands_new_rows_to_the_thumbnail_workers`：加图后不调 `update`，直接离屏 `cpui::Context::frame` 画一帧 → 任务已交给 worker、队列清空；再收结果 → `Ready`。（去掉 `main_ui` 里的 pump 调用这条测试失败。）
  - 原有 `new_app_starts_idle_without_shortcuts_until_main_registers_them` 增加断言：新 app 没启动缩略图线程、队列为空。
- M1 / M2 原有的 71 个不变（compress 26、ssim 8、selection 8、queue 6、paths 5、clipboard 5、capture 4、main 9）。

### 真机跑了一遍（M3，release 二进制 + GUI 自动化 + 文件 / 像素校验）

测试环境：`.tmp/testimgs` 里 5 个文件——`photo.jpg`（1600×1200 JPEG，500,293 B）、`portrait.jpg`（900×1200 JPEG，31,811 B）、`wide.png`（1600×1000 PNG，7,283 B）、`alpha.png`（400×300 RGBA PNG，1,150 B）、`broken.jpg`（51 B 文本改了后缀）；粘贴源 `.tmp/paste-src.png`（600×400 PNG）；`.tmp/many/` 500 张 640×480 JPEG（7.8 MB）。键鼠同 M2（Alma 辅助功能动作 + HID 级 CGEvent）；缩略图区域对比用 PIL / numpy。

| 操作 | 观察 / 结果 |
| --- | --- |
| `target/release/anypic photo.jpg portrait.jpg wide.png alpha.png broken.jpg` | 5 行：`photo.jpg`、`portrait.jpg`（竖图只显示中间 4:3）、`wide.png`（宽图左右被裁）、`alpha.png`（透明保留）各显示自己的缩略图；`broken.jpg` 是浅灰方块 + 文件图标（悬停提示「无法生成缩略图：文件不是可解码的 JPEG / PNG 图片」）；无崩溃 |
| 点「压缩」（自动 / 不缩放 / 目标关）再点「导出」 | 4 张完成（`photo.jpg` 488.6 KB → 388.9 KB 等）+ `broken.jpg` 失败 · 不是 JPEG / PNG（只支持这两种）；导出写出 `photo-anypic.jpg`（398,184 B）、`portrait-anypic.jpg`（9,818 B）、`wide-anypic.png`（7,248 B）、`alpha-anypic.png`（936 B）；导出前后缩略图列（x 36–112）逐像素相同（max diff 0） |
| 最终一轮：`photo.jpg` + `wide.png` + `broken.jpg` 启动 → 点「截图」→ overlay 里拖 300,200 → 900,600 | 存 `~/Pictures/AnyPic/shot-20261229-111821.png`（600×400，65,374 字节）→ 队列多一行，缩略图就是刚截的屏幕那一块（`screens/06-m3-thumbnails.png` 第 4 行） |
| ⌘V（剪贴板里是 600×400 PNG） | 存 `~/Pictures/AnyPic/paste-20261229-111828.png`（4,140 字节）→ 队列多一行 + 缩略图（06 第 5 行）。**第一次粘贴**（`paste-20261229-111033.png`）时这一行一直停在浅灰占位方块 → 查出是「帧里新加的行没有提交缩略图任务」（见上），修好后重测正常 |
| 点「添加图片…」→ 文件对话框选 `portrait.jpg` → Open | 队列多一行 `portrait.jpg`，缩略图随即出现（对话框那条路径也走 `add_paths` + 帧内 pump） |
| 点「压缩」 | `photo.jpg` 488.6 KB → 388.9 KB · 省 20%；`wide.png` 7.1 KB → 7.1 KB · 省 0%（未压小，保留原图）；`broken.jpg` 失败；`shot-20261229-111821.png` 63.8 KB → 49.7 KB · 省 22%；`paste-20261229-111828.png` 4.0 KB → 3.4 KB · 省 17%；底部「完成 4/5 张 · 563.6 KB → 449.0 KB · 省 20% · 1 张失败」→ `screens/07-m3-compressed.png`；压缩前后缩略图区域（x 36–112, y 280–600）逐像素相同（max diff 0） |
| 500 张：`target/release/anypic .tmp/many/*.jpg` | 启动后 1.63 s 截屏：窗口已是「共 500 张」、第一屏缩略图已经显示（此时 RSS 64,488 KB、CPU 196%）；加载中滚轮往下滚照常响应、滚到的行直接带缩略图（img-023…img-027 都有图）；约 3–4 s 全部解完（RSS / CPU 见上表）；滚到底 img-495…img-499 也都有缩略图 |

## M2 的验证（2026-12-27，仍然有效）

### 命令与结果

| 命令 | 结果 |
| --- | --- |
| `cargo build --release` | 通过，无警告；`target/release/anypic` = **5,887,968 字节（5.61 MiB）** |
| `cargo test` | **71 passed, 0 failed**（compress 26、ssim 8、selection 8、queue 6、paths 5、clipboard 5、capture 4、main 9） |
| `./scripts/bundle.sh` | 通过；`dist/AnyPic.app` 内 `Contents/MacOS/anypic` = 5,952,256 字节（签名后变大）、`Resources/AppIcon.icns` = 1,699,044 字节、`Info.plist` 过 `plutil -lint`；`codesign --verify --strict` = valid；`dist/AnyPic-0.3.0.dmg` = 4,954,087 字节（4.7 MB）；`du -sh dist/AnyPic.app` = 7.3M |
| `spctl -a -vv dist/AnyPic.app` | rejected（ad-hoc 签名、未 notarize，预期如此；本地构建无 quarantine，`open` 正常） |
| `hdiutil attach -readonly dist/AnyPic-0.3.0.dmg` | 挂载为 `/Volumes/AnyPic 0.3.0`：`AnyPic.app` + `Applications -> /Applications`；卷内 app 的 `codesign --verify --strict` 通过；`hdiutil detach` 正常 |
| `open dist/AnyPic.app` | 窗口出现：`alma cu windows` 显示 `AnyPic 860×708`，`alma cu snap` 是 `AnyPic (com.anypic.desktop)`；截图确认渲染正常；在这个 .app 里按 ⌥⌘S 弹出 1920×1080 的「AnyPic 截图」overlay、拖 600,300→1000,560 存出 `shot-20261227-205329.png`（400×260，138,498 字节）、提示「已截图 400 × 260 px · 已加入队列（shot-20261227-205329.png）」；Esc / 热键再开再 Esc 都能取消并回到主窗口 |
| `swift scripts/measure_startup.swift "$PWD/target/release/anypic" 7` | 7 次：**min 259.4 · median 273.4 · max 601.9 ms**（最大是首次冷启动；之后 6 次 259–278 ms） |
| `swift scripts/measure_startup.swift "$PWD/dist/AnyPic.app/Contents/MacOS/anypic" 7` | 7 次：**min 283.8 · median 307.3 · max 332.6 ms** |
| `ps -o rss= -p <pid>` | 空闲（空队列、release 二进制）**45,852 KB**；.app 二进制空闲（3 张排队）46,072 KB；压 3 张（1600×1200 JPEG + 640×480 PNG + 400×300 PNG）期间每 50 ms 采样峰值 **134,228 KB**，结束后 56,836 KB；overlay 打开（整屏 1920×1080 截屏）期间 **88,100 KB**，Esc 后 63,892 KB |

单测覆盖（M2 新增的 24 个 + 相关项）：

- `paths::tests`（5）：`{prefix}-{stamp}.png` / `-2` / `-3` 命名；时间戳形状；`write_unique_png` 自动建目录、同秒编号、**不覆盖已有同名文件**；`~` 缩写只缩 home 下的路径。
- `clipboard::tests`（5）：JPEG 结果 → PNG 转码后尺寸相同且像素与解码后的 JPEG **完全相等**；PNG 结果字节**原样**上剪贴板（不重编码，含透明）；`ClipboardImage` 的 size / png 内容与预期一致；粘贴写入 `paste-<stamp>.png` 及同秒 `-2` `-3`；非 PNG 数据被拒绝且不落盘。
- `selection::tests`（8）：点击不算拖拽；四个方向的拖拽规范化；拖拽夹在窗口内；小数坐标覆盖到对应像素；1× 屏一一对应；Retina 2× 映射到物理像素；像素矩形不越出图像；零面积 / 零窗口没有像素矩形。
- `capture::tests`（4）：裁剪取到正确的行列像素；越界矩形报错；保存的 PNG 解码后与裁剪像素一致；同秒截图得到不同文件名。
- `main::tests`（9，新增 2）：默认快捷键 = `Shortcut::command('s').alt()`，macOS 上显示为 `⌥⌘S`；`AnyPicApp::new()` 不注册全局快捷键（由 `main()` 注册，失败只提示不退出）。
- M1 原有的 compress 26 / ssim 8 / queue 6 / main 7 不变。

### 真机跑了一遍（M2，release 二进制 + GUI 自动化 + 文件 / 剪贴板校验）

测试环境：`.tmp/testimgs` 里 3 张图（`photo.jpg` 1600×1200，500,293 B；`shot.png` 640×480，148,137 B；`alpha.png` 400×300 RGBA，1,149 B）。键鼠用 Alma 的辅助功能动作和 HID 级 CGEvent（等同真实键盘 / 鼠标）；剪贴板用 `NSPasteboard` 读 PNG 原始字节；目录用 `ls` 和 `.tmp/pictures-before.txt` 对照。

| 操作 | 观察 / 结果 |
| --- | --- |
| ⌘V（剪贴板里是文字） | 提示「剪贴板里没有图片」，不产生文件 |
| ⌘V（剪贴板里是 PNG，`shot.png` 原图） | 存 `paste-20261227-201439.png`（148,137 字节）并加入队列、提示「已粘贴剪贴板图片 · 640 × 480 px → ~/Pictures/AnyPic/paste-…png」；再按几次各得一个新的时间戳文件（`paste-20261227-201453/54/58.png`）；同一秒内的重名由 `-2`、`-3` 序号避免（单测覆盖） |
| 点「截图」 | 主窗口隐藏 → 约 0.45 s 后 overlay 盖满 1920×1080（含菜单栏、Dock）：整屏压暗 + 顶部提示胶囊「拖拽框选 · Esc / 右键取消」+ 十字光标 |
| overlay 里拖 420×300 逻辑 px | 存 `shot-20261227-201520.png`（420×300，17,107 字节）；overlay 关闭、主窗口回来、队列多一行「待压缩」；提示「已截图 420 × 300 px · 已加入队列（shot-20261227-201520.png）」；保存的 PNG 与对同一屏的 `screencapture` 按同一矩形裁剪的结果对照过：主体一致（平均差 4.0/255，来自选区白边描住的边缘像素和实时画面变化） |
| overlay 里按 Esc（按钮打开的） | 关闭、不保存、提示「已取消截图。」 |
| overlay 里右键 | 同上（取消） |
| overlay 里单击不拖 | 「选区太小，已取消截图。」，不保存 |
| 全局 ⌥⌘S（HID 注入；app 在前台） | overlay 打开；Esc 取消 →「已取消截图。」；再按 → 拖 500,250→900,500 → 存 `shot-20261227-205037.png`（400×250，19,258 字节） |
| ⌘H 隐藏 anypic（Alma 成为前台 app）→ 按 ⌥⌘S | anypic 被唤起、overlay 打开；Esc 取消正常 |
| 压缩 3 张 + 1 张截图（自动 / 不缩放 / 目标关） | `photo.jpg` 488.6 KB → 388.9 KB · 省 20%；`shot.png` 144.7 KB → 116.6 KB · 省 19%；`alpha.png` 1.1 KB → 934 B · 省 19%；`shot-20261227-205037.png` 18.8 KB → 11.2 KB · 省 40%；底部「完成 4/4 张 · 653.2 KB → 517.6 KB · 省 21%」；每行出现「复制」按钮，主按钮变「导出」 |
| 点 JPEG 行的「复制」 | 提示「已复制压缩结果 · 原 488.6 KB → 388.9 KB」；剪贴板类型 `public.png, Apple PNG pasteboard type, public.tiff, …`；PNG 4,600,004 字节（1600×1200）；解码后像素与导出 `photo-anypic.jpg` 的解码结果逐像素相等 |
| 点 PNG 行的「复制」 | 剪贴板 PNG 119,351 字节，和该行压缩结果（无损 PNG）字节完全相同 |
| 紧接着 ⌘V | 存 `paste-20261227-205141.png`（119,351 字节，与剪贴板字节相同）、加入队列；提示「已粘贴剪贴板图片 · 640 × 480 px → ~/Pictures/AnyPic/paste-20261227-205141.png」；底部「共 5 张 · 已完成 4 张」、主按钮回到「压缩」 |
| 打包后的 `dist/AnyPic.app`（`open`，见上表） | 窗口正常；热键 overlay、拖拽保存、Esc 取消都正常 |

**自动化注记**：用辅助功能直接把按键投递到进程（`alma cu press_key Escape --pid=…`）时，如果是**全局热键打开**的 overlay，第一次按键会被 AppKit 吞掉一次（窗口收到一次 `Focused false`，之后才恢复；按钮打开的 overlay 没这个问题）。用 HID 级 CGEvent（`.cghidEventTap`，和真实键盘同一路径）则第一次就正常。上述 Esc 验证都是用 HID 级事件做的；该现象只影响这一种「直接投递到 pid」的测试手段。期间排查过 overlay 的 NSApp key window / firstResponder / 输入，都是对的（`key_is_overlay=true`、`first_is_view=true`），所以代码上保留 `app.focus_window(overlay_window())` 这一句（app 激活 + overlay 成为 key window）。

### M1 的验证（2026-12-27，同日更早一轮，仍然有效）

- SSIM 与旧版 `quality.go` 对照（同一组 PNG 像素）：≤1024 的图 10 位小数一致；>1024 的图差 6.8e-6（1280×800 截图）到 2.6e-3（1200×800 照片，SSIM 0.917 的高失真对），原因是旧版先彩色缩放取整再算灰度。
- 15 张测试图（含 4 张 3000×2000）两轮真机压缩：自动质量轮的 JPEG 质量落在 30–82、SSIM 全部 ≥ 0.98（悬停「自动质量 Q82 · SSIM 0.982」等）；PNG 逐像素相等；透明保留；`logo.png` 未压小保留原图字节；APNG / 改名 GIF 报错。目标体积 500 KB 轮：`big-noisy20.jpg` 从 Q44 降到 Q42（509,462 B ≤ 512,000），`big-noisy32.jpg` Q30 仍超标「未达目标」，其余不变；15 张原图 SHA-256 全部未变。
- 输出格式 JPG + 长边 800 + 目标体积 500 KB：缩放标签、`透明 → PNG`、汇总文案、置灰的 WebP 项都符合预期（WebP 项现在写「暂不支持」）。
- 当时的内存：空闲 45,424 KB，15 张大图目标体积轮峰值 201,792 KB，结束后约 70 MB。

## 依赖及理由

| crate | 版本 | 用来做什么 | 为什么选它 |
| --- | --- | --- | --- |
| `cpui` | 0.4.3 | 窗口、控件、事件、文件对话框、拖放、剪贴板（`copy_image` / `clipboard_image`）、`Bitmap` | 任务指定的 UI 框架（Winc 同款，CPU 渲染、无 webview） |
| `cpui-desktop` | 0.4.3 | `GlobalShortcuts`：全局快捷键（macOS 上是 Carbon hot key，不需要辅助功能权限） | 任务指定；纯 Rust，不引入 C 依赖 |
| `cpui-render` | 0.4.3 | `cpui_render::png::encode`：把裁剪出来的 RGBA 编成 PNG | CPUI 自带的纯 Rust PNG 编码器，直接吃 RGBA（不用先包成 `image` 的类型） |
| `image` | 0.25.10（`default-features = false`, features `jpeg`, `png`） | 解码（zune-jpeg / png）、Lanczos 缩放、盒平均（`imageops::thumbnail`，缩略图）、PNG 编码（压缩结果、JPEG → 剪贴板 PNG） | 纯 Rust 且关闭默认特性后不带任何 C 编解码器（无 libwebp / tiff 等）；一个 crate 覆盖解码、缩放、PNG 写 |
| `jpeg-encoder` | 0.7.1 | JPEG 编码 | 纯 Rust、零依赖；支持 4:2:0 和优化 Huffman 表，同等质量下比 `image` 自带编码器小 20–40% |
| `objc2` | 0.6（仅 macOS） | `msg_send![window, setLevel: 1000isize]` 把 overlay 的 NSWindow 提到 `NSScreenSaverWindowLevel` | CPUI 的 `always_on_top` 只到 floating level（3），盖不住菜单栏 / Dock；spike 里已证明可用，只读 window 句柄 + 一条消息，纯 Rust |
| `windows-sys` | 0.61.2（仅 Windows） | 主屏 GDI 截图、Pictures Known Folder、本地时间 | 复用锁文件已有版本，直接调用系统 API，不新增图片编解码 C 库或 PowerShell 截图子进程 |

SSIM 没有引入 crate：按 `quality.go` 自己实现（`src/ssim.rs`），因为要的是和旧版同一套数值定义。macOS 截图用系统的 `/usr/sbin/screencapture`（子进程，不是 C 依赖）；Windows 使用原生 GDI。
传递依赖里没有 `cc` / `cmake` / `bindgen` / `*-sys` 图像库；`core-foundation-sys`、`objc-sys` 只来自 CPUI 的 winit / accesskit（macOS 窗口层）和 objc2。`[profile.release]` 开了 `strip`、`lto = "thin"`、`codegen-units = 1`。

## 文件结构

```
anypic-v2/
├── Cargo.toml / Cargo.lock
├── .github/workflows/macos-ci.yml # 分支推送 / PR：macOS 双架构检查、打包与上传
├── .github/workflows/windows-ci.yml # Windows x64 原生检查、ZIP、启动冒烟与上传
├── docs/WINDOWS.md                # Windows 下载、校验、运行、本地打包及验证边界
├── docs/releases/0.8.0.md          # M7 轻量预览、验证记录与未发布边界
├── README.md
├── SCOPE.md                      # v2 功能范围（含 2026-12-27「设计调整」与范围收窄）
├── assets/icon.png               # 1024×1024 应用图标（来自旧仓库 ~/Project/anypic/resources/icon.png）
├── scripts/
│   ├── bundle.sh                 # → dist/AnyPic.app（+ ad-hoc 签名）和 dist/AnyPic-<version>.dmg
│   ├── bundle-windows.ps1        # 消费 Windows release exe，检查并生成 ZIP + 校验 / 构建信息
│   ├── smoke-windows.ps1         # 仅 CI：隔离 APPDATA，启动解压 exe；无桌面时明确 skipped
│   └── measure_startup.swift     # 量「启动到窗口出现」的脚本
├── screens/                      # 真机截图：01-empty … 05-m2-compressed，06/07-m3-*，08-m4-settings（M4）
├── dist/                         # 保留的 0.6.0 历史候选：AnyPic.app、AnyPic-0.6.0.dmg
└── src/
    ├── main.rs                  # CPUI 界面、状态机、压缩/导出/复制/截图/缩略图后台线程、overlay 窗口与绘制、设置开关
    ├── prefs.rs                 # 设置持久化（M4–M6）：开关、编码参数、导出位置及卡片预设；手写 JSON 与未知成员保留
    ├── frame.rs                 # 纯像素卡片美化：预设、checked 布局、预算、圆角、外侧描边 / 阴影及透明缩放
    ├── preview.rs               # 轻量完整图预览：后台单飞、受限缓存、来源失效和缩放 / 平移几何
    ├── compress.rs              # 核心管线：嗅探、解码、缩放 / 美化、自动质量、目标体积；仅压缩时保留原图
    ├── ssim.rs                  # SSIM：灰度、高斯窗、Lanczos、Prepared 缓存与内容矩形行视图
    ├── queue.rs                 # 队列：扩展名过滤、文件夹展开、去重、上限、导出命名防覆盖
    ├── paths.rs                 # Pictures/AnyPic（Windows Known Folder）、本地时间戳、同秒去重、不覆盖
    ├── clipboard.rs             # 压缩结果 → PNG 字节 / ClipboardImage；粘贴的 PNG 落盘
    ├── capture.rs               # 平台分发、BGRX 纯像素 / 预算检查、裁剪 RGBA → PNG 保存
    ├── capture/windows.rs       # Windows 主屏 GDI、top-down DIB、句柄 RAII 与不透明 RGBA
    ├── selection.rs             # overlay 几何：LogicalRect / PixelRect、from_drag、to_pixel_rect
    └── thumb.rs                 # 缩略图（M3）：center_crop、render、round_corners、load、Pool（2 worker + epoch）
```

`frame.rs`、`compress.rs`、`ssim.rs`、`queue.rs`、`paths.rs`、`prefs.rs`、`clipboard.rs`、`capture.rs`（裁剪 / 命名部分）、`selection.rs`、`thumb.rs` 不依赖 CPUI 界面，可以单独单测；`main.rs` 里测纯函数（字节格式化、百分比、截断、设置默认值与差异比较、提示文案、悬停文案、快捷键默认值）和接线（缩略图任务入队、worker 结果写回、帧内提交、行高、开关 → 热键 / 存盘 / 剪贴板）。

## 历史版本的已知问题 / 限制（M1–M4）

以下保留历史记录，M5 已补齐参数记忆、队列恢复等能力，M6 增加轻量卡片美化，M7 增加轻量成品预览；当前行为见前面的 M9 章节，各里程碑验证记录只描述对应版本，不互相代替。

**M4 新引入的**

- **只能开关，不能改键**：快捷键固定 ⌥⌘S（范围外：录制新组合键）。
- **只存这两个开关**：格式 / 缩放 / 目标体积 / 导出位置 / 窗口位置大小都不持久化；没有「恢复默认」按钮。
- **和 v1 版 AnyPic 共用一个 `settings.json`**（`~/Library/Application Support/AnyPic/settings.json`，v1 的 `format` / `presets` / `screenshotShortcut` … 就在里面）。v2 保存时保留 v1 的成员、只加 / 改两个键（v1 的 Go `json.Unmarshal` 忽略它们），实测 v1 的文件其它内容逐字节不变；**但 v1 自己保存设置时会按它的 struct 重写整个文件，把 v2 的两个键丢掉** → v2 下次启动回到默认（都开）。v1 退役后就没这回事；如果要在 v1 还在用的时候彻底隔离，可以改成写 `settings-v2.json`（没这么做是因为任务书指定的就是 `settings.json`）。
- **启动时注册失败不写盘**：存的是「开」但系统拒绝（被占用等）→ 这次运行开关显示关 + 提示，文件里仍是 `true`，下次启动再试；这时窗口上的「关」和文件里的 `true` 不一致，直到用户手动点一下开关才写盘。
- **真机上没复现过「被别的程序占用 → 注册失败」**：macOS 的 Carbon 热键按进程注册，两个 AnyPic 实例都能注册同一个 ⌥⌘S（不报 `Taken`），此时按一次两个实例都会弹 overlay（单实例在范围外，M2 已知问题里也记过）。所以「失败退回关」只有单测和 off-main-thread 的真实拒绝覆盖。
- **剪贴板会被截屏覆盖**：开关开着（默认）时每次截图都把剪贴板换成那张 PNG（和「复制」按钮一样的行为）；截出来的 PNG 是落盘文件的原字节，没有额外转码。
- **开关旁边始终标着 ⌥⌘S**（即使关着），写着「启用截图快捷键」——它就是「这个开关管哪个键」；其它提示文案在关着时不再提快捷键。
- **`settings.json` 的写入是 tmp + rename**，没有文件锁：两个实例同时改开关后写者胜（每个实例启动只读一次，之后以自己的内存状态为准）。

**M3 新引入的**

- **缩略图固定 4:3 居中裁切**：不是等比缩放留白；宽截图 / 长截图 / 竖图只显示中间那一块，看不出整图的长宽。没有点击放大 / 预览。
- **只在 1× 屏实测**：位图按 2× 渲染（128 × 96），本机 1920×1080 @1× 上由 CPUI 平均到 64 × 48 显示；Retina 屏上的清晰度只有设计上的保证（1:1），没在 Retina 上真跑过。深色模式下的占位方块 / 文件图标只用主题色，没有专门截图看过。
- **缩略图是加图那一刻的原文件**：外部改了文件不会更新，清空重加才重读。不读 EXIF 方向（和压缩一致），带旋转标记的竖拍 JPEG 在缩略图里是躺着的。
- **不是 JPEG / PNG 的文件一律显示文件图标**（GIF、WebP、HEIC、BMP、TIFF…）；APNG 显示第一帧。
- **大图缩略图要时间**：4000×3000 JPEG 解码 65 ms + 渲染 40 ms；2 个 worker 并行，500 张 640×480 约 3–4 s 全部完成（期间窗口照常操作，新行先显示灰色方块）。12 MP 大图解码一次的临时缓冲约 48 MB（同时最多 2 张）。
- **内存**：每张常驻 48 KiB 位图（500 张 ≈ 24 MB）；RSS 比空闲高出的还包括解码整图时分配器留下的临时缓冲：3 张 1600×1200 级照片加载后 61 MB（空闲 46 MB），500 张 640×480 平台 80 MB。
- **没有缩略图磁盘缓存**：每次启动重新解码。

**M2 新引入的**

- **只截主显示器**：`screencapture -D 1` 截主屏，overlay 也只铺在主屏的 bounds 上；其他显示器既不被压暗也选不到。
- **只在 1× 屏实测**：逻辑 → 物理像素的换算（Retina ×2、floor/ceil、夹边）只有单元测试 `maps_to_physical_pixels_on_a_retina_display` 等覆盖，没在真 Retina 屏上跑过；多屏、不同缩放、深色模式下的 overlay 外观也没细调。
- **屏幕录制权限**：`screencapture` 首次运行可能触发系统「屏幕录制」授权提示；本机（终端 / 辅助工具已有权限）没有弹窗。
- **没有 ⌘C 快捷键**：只有每行「复制」按钮（任务书二选一）。
- **复制 JPEG 结果的 PNG 用 Fast 压缩**：剪贴板是临时的，速度优先；1600×1200 的照片结果在剪贴板上约 4.6 MB。
- **粘贴只认 PNG 剪贴板数据**（CPUI 的 `ClipboardImage` 只有 PNG）；别的程序放在剪贴板里的图片若没有 PNG 表示，会提示「剪贴板里没有图片」。粘贴出的 `paste-*.png` 会一直留在 `~/Pictures/AnyPic/`。
- **快捷键固定 ⌥⌘S**（M4 起设置卡片里有「启用截图快捷键」开关，见上），没有改键界面；被别的程序占用时只显示提示，「截图」按钮仍可用。没有单实例：重复启动会各开一个窗口（实测 macOS 上第二个实例也能注册同一个 hot key，没报错）。
- **overlay 交互简单**：只有一次拖拽框选；没有选区手柄 / 方向键微调 / 放大镜 / 窗口自动识别 / 标注。
- **ad-hoc 签名、未 notarize**：`codesign --force --deep --sign -` 生成的签名本机 `codesign --verify --strict` 通过、`open` 正常；但 `spctl -a` 会拒绝，带 quarantine 的副本（从网上下载 / 隔空投送）首次打开需要右键 → 打开。`--deep` 已被 Apple 标记为不推荐（单二进制 bundle 仍然有效）。
- **只有 x86_64**（本机架构），不是 universal binary。
- **自动化注记**：AX 直接投递到 pid 的第一次按键在热键打开的 overlay 上会被 AppKit 吞一次（见「验证」），HID 级（真实键盘路径）正常。
- **内存**：overlay 打开时 RSS 约 88 MB（整屏 1920×1080 RGBA 约 8.3 MB + 截屏 PNG + 渲染 surface）；压 3 张图（含 1600×1200）峰值约 134 MB。

**M1 遗留的**

- **自动质量比固定质量慢**：每张 JPEG 至少要编 1 次 + 解 1 次 + 算 1 次 SSIM，中段要 5–8 次；6 MP 照片 1.5–2.5 s/张，1.2 MP 约 0.5 s，0.8 MP 截图约 0.1 s。单后台线程顺序跑，大图多时整批要等几秒到十几秒（UI 不卡）。没有取消按钮（改设置会重置，但正在跑的那张会跑完）。
- **6 MP 大图内存峰值较高**：15 张（含 4 张 3000×2000）目标体积轮峰值 RSS 约 200 MB（SSIM 在 1024×683 工作尺寸上的 f64 平面 + 解码后的整张位图 + 编码缓冲）。2 MP 以内的图低得多；空闲约 45 MB。
- **自动质量按「大致单调」二分**：若 SSIM 随质量非单调，结果仍满足 SSIM ≥ 0.98（除非 Q92 都不够），但未必是全局最低的合格质量；Q30 先试保证平滑图只编一次且不会选高。
- **SSIM 与旧版在长边 >1024 时略有出入**（差 6.8e-6 到 2.6e-3）。
- **目标体积会把质量压到 SSIM 0.98 以下**：这是「上限约束」的直接结果；SSIM 按最终字节重测，悬停提示写明从自动质量下调。PNG 不受目标体积影响，只能提示「未达目标」。
- **没有在自动化里真跑拖放**：合成拖放事件会落到别的应用，所以「拖入文件/文件夹」的端到端路径没有实测；文件夹递归展开、去重、上限、跳过计数由 `queue.rs` 单测覆盖，`dropped_files()` 与文件对话框、粘贴、截图共用同一个 `add_paths`。
- **只在 macOS 实测**（Darwin 24.4，1920×1080 @1x）；没有在其他平台验证。
- **编码器不是 libjpeg-turbo**：`jpeg-encoder` 的 4:2:0 + 优化 Huffman 已接近常见工具，但输出都是 baseline，不支持渐进式。
- **PNG 重编码比 JPEG 慢**：每试一种滤波器就是一遍完整的 Best 压缩（> 4 MP 已减少到 3 种）。
- **PNG 一律转 8 位 RGB/RGBA**：灰度 / 16 位 / 调色板 PNG 会丢失原来的像素格式（体积没变小时会保留原图，但变小时就以 RGB 输出）。
- **元数据丢失**（见上）；没有 EXIF 方向处理。
- 视觉上没有打磨：默认 860×680 窗口的列表一次显示约 5 行（M3 行高 64，列表区约 344 px），超过就要滚动（列表可滚）；列表滚动条会稍微压住行尾文字。
