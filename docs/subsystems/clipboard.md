# 剪贴板文件引用与位图回退（#49）

## 职责边界

[clipboard.go](../../clipboard.go) 管理剪贴板写入、所有权租约、截图替换守卫、
文件引用副本与 Markdown 链接。[compressor.go](../../compressor.go) 的
`copyItemToClipboard` 选择压缩结果或原图，并按文件引用优先、PNG 位图回退的
顺序复制；`Cleanup` 清理会话临时文件。[src/clipboard.ts](../../src/clipboard.ts)
统一呈现实际复制内容。压缩编码、截图取图和导出文件不由此模块负责。

## Source of truth

- `ClipboardCopy` 的 `File`、`Format`、`Bytes`、`SourceFormat`、`SourceBytes`
  与 `Animated` 描述实际写入；`CopyOutcome.Clipboard` 把同样的信息交给截图
  自动管线与托盘提示。文件路径报告原始结果体积；PNG 回退报告重新编码后的
  实际体积，不能拿源文件大小冒充。
- `writeClipboardFileWithLease` 校验真实的普通文件，调用 MyGo 0.6.4 的
  `transfer.FileData`。依赖的原生后端分别写 macOS
  `NSPasteboardTypeFileURL`（`public.file-url`）、Windows `CF_HDROP` 和 Linux
  `text/uri-list`，不添加其他网络访问。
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
2. `prepareClipboardFile` 在应用自己的 `session-*` 临时目录内创建独立的
   `clipboard-*` 子目录。先写 `.pending`（权限 `0600`），再重命名为输出文件名；
   只有文件完整存在时才交给系统剪贴板。
3. 原生文件引用写入成功后保留副本并返回 `File=true`。不同时写 PNG 位图，
   让支持文件粘贴的接收方读取压好的原文件。
4. 建立副本或原生写入失败时删除未发布的副本，走原有 PNG 路径：PNG 保留原
   字节，其他格式解码后重编码；两种写入都经过同一租约机制。提示区分「已
   复制文件」与 PNG 实际体积；动图的位图回退说明只复制首帧。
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
  原生写入成功不证明微信、Slack、浏览器或其他应用接受该格式。接收方拒绝
  文件粘贴时无法据此自动检测并切换位图，用户可以通过已有导出流程使用文件。
- 采用数量上限，没有定时到期或后台定时清理：最新副本在后续复制、租约释放、
  重压缩和移除后继续有效，直到超过保留上限或退出；旧剪贴板历史中的第 33 个
  及更早引用可能失效。该取舍防止复用路径导致历史引用读到另一张图。
- 文件与位图写入必须共用原有租约保护，不能改用无 `OnRelease` 的便捷接口；
  截图自动替换仍必须经过 `CopyCaptureResult` 的租约及像素双重检查。
- 所有临时副本都在应用临时目录内，先落暂存文件再改名，不覆盖原图，不写
  设置以外的私有持久状态。测试使用 `t.TempDir()` 和 mock，不触碰真实剪贴板、
  用户图片、设置或网络。

## 验证命令

```sh
go test -race -run 'TestIssue49|TestCopy|TestScreenshotPipeline|TestScreenshotClipboard' .
go vet ./...
go test -race ./...
bun run typecheck
bun test
bun run generate
bun run generate
```

`TestIssue49*` 验证文件引用指向真实且字节一致的压缩副本、失败位图回退、
租约释放和副本保留/清理；`TestCopyCaptureResult*` 继续守截图的租约与像素检查。
平台写入可以 mock，真实接收应用的文件粘贴兼容性应在对应平台另行验收。
生成需比较两次执行后的字节，而非只看命令退出码。
