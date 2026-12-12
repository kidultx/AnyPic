# 场景预设与上次参数（#52）

## 职责边界

| 文件 | 职责 |
| --- | --- |
| [`presets.go`](../../presets.go) | `Preset`、内置默认值、参数校验、迁移、选择与增删改 |
| [`compressor.go`](../../compressor.go) | `Settings`、settings.json、入队参数、批次启动参数与压缩 |
| [`src/presets.ts`](../../src/presets.ts) | 参数映射、手动调整与命名规则；demo 的同等增删改状态转换 |
| [`src/preset-controls.ts`](../../src/preset-controls.ts) | 工具栏下拉、键盘操作、另存、编辑、删除与弹窗焦点 |
| [`src/main.ts`](../../src/main.ts) | 手动参数更新、串行保存、入队前等待保存、demo 的任务参数快照 |
| [`locales/`](../../locales/) | 内置名称、控件、说明、校验与错误的中英文文案 |

不增加编码器、网络访问、图片写入口或第二份设置文件。图片处理继续走
[压缩管线](compressor.md)，生成的 IPC 与目录访问器只由 `bun run generate` 更新。

## Source of truth 与数据模型

`Settings` 的五个平铺字段保存当前压缩参数；`Presets` 保存命名组合，
`ActivePreset` 保存当前选择。三者一起进入原有应用私有目录的 settings.json：

```json
{
  "format": "webp",
  "quality": 82,
  "maxDimension": 1600,
  "targetSize": 512000,
  "suffix": "-anypic",
  "presets": [
    {
      "id": "builtin-document",
      "name": "",
      "format": "webp",
      "quality": 82,
      "maxDimension": 1600,
      "targetBytes": 512000,
      "suffix": "-anypic"
    }
  ],
  "activePreset": "builtin-document"
}
```

这是展示相关字段的片段；主题、语言、输出位置和截图偏好仍在同一文件。
`Preset` 只有 `id / name / format / quality / maxDimension / targetBytes / suffix`
七个字段。自建项生成稳定的 `user-*` ID；更新保留 ID，允许同名项。

内置项的空 `name` 表示按 ID 查目录：`builtin-document` → `presetDocument`，
`builtin-social` → `presetSocial`，`builtin-lossless` → `presetLossless`。
默认名字随界面语言变化；用户自建或给内置项改的名字保留原文。编辑内置项时
若未改显示名称，仍保存空 `name`，不把当时的译文写死。

## 内置预设

| ID / 中文名 / 英文名 | 格式 | 质量 | 长边 | 目标字节数 | 后缀 |
| --- | --- | --- | --- | --- | --- |
| `builtin-document` / 发文档 / For documents | WebP | 82 | 1600 | 512000（500 × 1024） | `-anypic` |
| `builtin-social` / 发社媒 / For social media | JPG | 85 | 1920 | 0 | `-anypic` |
| `builtin-lossless` / 原图无损 / Original, lossless | PNG | 82 | 0（不限） | 0 | `-anypic` |

格式、长边和社媒质量按 #52 的用户需求；其他质量沿用应用默认 82，后缀沿用
`-anypic`。发文档的质量由目标搜索决定，82 只在关闭目标后作为普通质量；
PNG 无损，保存的质量值不参与编码。目标模式的下拉摘要不显示一个固定质量，
编辑器会禁用质量并说明；实际结果仍报告搜索质量或无损格式限制。

## 主要运行路径

1. 启动：`loadSettings` → `normalizeSettings` → 迁移并校验预设列表；有效的
   `ActivePreset` 把当前保存的预设内容应用到五个平铺参数，旧平铺值不能盖过
   已编辑的预设。`ActivePreset` 为空时保留最后手动参数。
2. 选择：`SelectPreset` 应用五个参数并持久化选中 ID；`targetBytes` 映射为
   原有 `Settings.TargetSize`，正值进入目标体积模式，0 退出该模式。
3. 另存：`presetFromSettings` 从当前参数捕获全部五项；`SavePreset` 创建新 ID
   并选中。自定义目标即使不是整 KB 也保留精确字节数。编辑只修改指定 ID，
   编辑选中项才同步当前参数，编辑其他项不切换当前选择。
4. 手动调整：`applyManualPatch` 清空选中 ID，保留预设内容，普通更改经 220ms
   防抖保存。`writeSettings` 串行处理保存与预设操作，并保留请求期间的新编辑；
   文件选择、拖入/打开、粘贴、截图与启动压缩之前的 `flushSave` 等待写入。
5. 入队：`addPaths` 在开始读取输入时捕获 `compressionParameters`，挂在每个
   `Item` 上。选择、编辑、另存和删除预设均不更改这份参数或已完成的 Outcome。
6. 启动批次：`startCompressionIDs` 为每个目标项复制 `runSettings[id]`，
   `runBatch` 的 worker 只使用这份值。切换预设或新图加入不取消、不改变当前
   批次；新图等待下一批。自动、全量、指定 ID 与失败重试共享此入口。

## 状态转换与兼容

| 事件 | 选择状态与参数 |
| --- | --- |
| 选择预设 | ID 选中，当前参数取该项；已有队列保持参数 |
| 选择「自定义参数」 | 清空 ID，沿用当前参数，不另存一份历史手动参数 |
| 手动改变压缩参数 | 清空 ID，保存新参数；预设内容不变 |
| 编辑选中预设 | ID 保持，当前参数取编辑后内容；已有队列保持参数 |
| 删除选中预设 | 清空 ID，保留最后参数；不自动选其他项 |
| 重启 | 有效 ID 取当前预设内容；无 ID 恢复手动参数 |
| 老文件缺少 `presets` 或值为 `null` | 补三个默认项，不自动选中，不改原有手动参数 |
| 已有列表，包括 `[]` | 保留用户列表，不补缺项，不复活删除的内置项 |
| 选中的 ID 已不存在 | 清空 ID，保留平铺参数 |

ID 为空、重复或没有名字的自建项被归一化过滤；格式、质量、尺寸、目标字节
与后缀复用当前设置的校验边界。设置输入、返回值和快照复制列表，不能通过
IPC 返回值改写内部存储；磁盘写入也串行化，快速操作不会留下更旧的文件。

## 重要约束

- 预设不覆盖 `OutputMode / OutputFolder`、主题、语言、自动处理开关、截图
  快捷键、剪贴板/截图管线、截图工具、Dock 或开机启动。保存位置仍由用户
  现有设置决定，导出名称来自各项已完成的 Outcome。
- **预设切换只影响之后加入的图片。** 保留原有手动调整并显式重新压缩的能力：
  手动更改会更新队列参数并提示重新压缩；运行批次已经复制的值仍不受影响。
  预设操作不会产生「设置已更改」徽标或触发自动重压。
- PNG 与透明图片的目标体积限制、未达目标标记、动画保帧和原图保护继续遵循
  既有压缩契约。预设不许把 PNG 质量或目标上限说成能保证生效。
- desktop 的预设只进 settings.json；浏览器 demo 只在内存模拟，刷新重置，
  不创建本机用户设置或图片文件。

## 验证

[`presets_issue52_test.go`](../../presets_issue52_test.go) 覆盖增删改与存盘/读回、
迁移、默认值、手动参数与选中项恢复、已完成和待处理项隔离、运行中切换与
追加、四种压缩入口、真实失败后的重试、手动重压、边界与并发写入。
[`tests/presets_issue52.test.ts`](../../tests/presets_issue52.test.ts) 覆盖参数映射、
精确目标捕获、名称本地化、用户原文、demo 增删改与手动选择状态。
测试图片由代码在 `t.TempDir()` 合成，不读写用户设置、截图目录或原图目录。

```sh
go vet ./...
go test -race -count=1 -timeout 25m ./...
bun run typecheck
bun test
bun run generate
bun run generate
git diff --exit-code -- src/mygo.ts src/locales.ts locales/catalog_gen.go src/redaction-block-size.ts
bun run dev:web
```

界面验证：亮/暗 × 中/英，最小 940×640；选择预设、精确自定义目标另存、
编辑/删除内置和自建项、空列表、键盘选择/关闭、弹窗焦点，以及运行中切换。
