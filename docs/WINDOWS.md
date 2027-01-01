# AnyPic 0.7.0 · Windows x64 开发版

这是 Rust + CPUI 原生桌面版，提供 **Windows x64 便携 ZIP**，不是安装器或正式 GitHub Release。目标平台为 Windows 10 / 11 x64；GitHub CI 使用 Windows Server 2025 runner，不能代替两个客户端系统的全部真机验收。

## 下载与运行

1. 在 GitHub Actions 找到所需提交的 **Windows CI**，确认构建成功。
2. 下载 **Artifacts → `AnyPic-0.7.0-Windows-x86_64`**。GitHub 可能要求登录，产物保留 30 天。
3. 解压 GitHub 的附件 ZIP，得到：
   - `AnyPic-0.7.0-Windows-x86_64.zip`：应用便携包；
   - `SHA256SUMS-Windows-x86_64.txt`：便携包的 SHA-256；
   - `BUILD-INFO-Windows-x86_64.txt`：源提交、工具链、架构、签名及实际启动冒烟状态。
4. 核对内层便携包的校验和，然后将它解压到一个**新的目录**。不要覆盖唯一的旧版或回退副本。
5. 双击 `AnyPic.exe`。它是 GUI exe，不附带黑色控制台；可拖入 JPEG / PNG 文件或文件夹，也可以通过选择器添加。

附件目录中可用 PowerShell 检查（以下检查 / 解压命令不要求 PowerShell 7）：

```powershell
$zip = '.\AnyPic-0.7.0-Windows-x86_64.zip'
$expected = ((Get-Content -LiteralPath '.\SHA256SUMS-Windows-x86_64.txt' -TotalCount 1) -split '\s+')[0]
$actual = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
if ($actual -ne $expected) { throw 'SHA-256 校验失败，停止运行' }
Expand-Archive -LiteralPath $zip -DestinationPath '.\AnyPic-0.7.0-Windows-x86_64'
```

运行应用不需要 Rust、PowerShell 7 或 WebView2。构建使用静态 CRT，打包检查会拒绝额外 VC runtime DLL 依赖；Windows 系统 DLL 仍由操作系统提供。

**包未签名。** Windows 可能显示 SmartScreen / 安全提示。只运行已经确认来源、源提交和校验和的包；不关闭 Defender / SmartScreen、不添加全局排除、不绕过系统安全机制。无法运行时记录错误并停止。

## 使用与文件位置

- 截图：点击「截图」或按 **Ctrl+Alt+S**；隐藏主窗口后，冻结主显示器画面并框选，Esc / 右键取消。Windows 使用原生 GDI，不调用 macOS 的截图程序或 PowerShell 截屏。
- 粘贴图片：**Ctrl+V**；原始 PNG 落盘并入队。剪贴板文件引用不在范围内。
- 原始截图 / 粘贴文件：系统 **Pictures 已知文件夹 / `AnyPic`**，尊重 OneDrive / 用户重定向，不要求 `HOME`。默认通常是 `%USERPROFILE%\Pictures\AnyPic`，重定向后可能不同。
- 文件名：`shot-YYYYMMDD-HHMMSS.png` / `paste-YYYYMMDD-HHMMSS.png`，使用本地时间；同秒保存自动编号，不覆盖旧图。
- 配置：`%APPDATA%\AnyPic\settings.json`。记住压缩、导出、美化参数及两个截图开关；队列和未导出的内存结果不跨重启恢复。
- 美化默认关闭。开启后只作用于处理结果，复制 / 导出共用同一成品；原始截图及「截图后复制到剪贴板」仍是无美化的原始 PNG。
- 仅 JPEG / PNG，透明源请求 JPG 仍回退 PNG；不保证目标体积必定达标。只支持主显示器截图，没有多屏选择、托盘、文件关联、自动更新或单实例保护。

## Windows 本地构建

需要 Rust **1.101.0**、Visual Studio C++ Build Tools / Windows SDK，以及 **PowerShell 7**（仅打包脚本需要）。在仓库目录执行：

```powershell
rustup toolchain install 1.101.0 --profile minimal --component rustfmt --component clippy
rustup target add x86_64-pc-windows-msvc --toolchain 1.101.0
$env:RUSTUP_TOOLCHAIN = '1.101.0' # 当前 shell，也让打包元数据使用同一工具链

# 只作用于 Windows target；不要使用覆盖它的全局 RUSTFLAGS / CARGO_ENCODED_RUSTFLAGS。
$env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = '-C target-feature=+crt-static'
cargo +1.101.0 fmt --check
cargo +1.101.0 test --locked --target x86_64-pc-windows-msvc
cargo +1.101.0 clippy --locked --all-targets --target x86_64-pc-windows-msvc -- -D warnings
cargo +1.101.0 build --release --locked --target x86_64-pc-windows-msvc

# 消费刚刚构建的 exe，不重新编译；拒绝覆盖已有同名产物。
./scripts/bundle-windows.ps1
```

脚本通过 `vswhere` 定位 `dumpbin`，检查真实 PE 架构 / GUI 子系统、运行库 imports、ZIP 清单及解压文件哈希；生成 `dist/` 的三个附件。重复打包请选择新的 `-OutputDirectory`，不要删除或覆盖唯一旧包。已有 macOS `dist/` 候选不会被清空。

本地打包默认**不启动应用**。`-Smoke` / `smoke-windows.ps1` 仅供 Windows GitHub Actions runner 使用，避免打包操作占用真实用户桌面。

## 验证边界

- 原生 Windows CI 执行锁定依赖的回归测试、严格 Clippy、release 构建和 ZIP 验证，不是只在 Mac 上跨编译。
- CI 在输入桌面可用时启动**解压后的 exe**，传入自造 PNG，隔离 APPDATA 并关闭截图热键 / 自动复制，检查窗口创建、响应及正常关闭。无可用桌面时明确记录 `SKIPPED`；包的构建信息给出实际状态，不把跳过算成 GUI 通过。
- 启动冒烟只证明加载 / 启动，不等于截图、剪贴板、拖放、文件选择器、美化操作或首次安装的完整端到端验收。
- 100% / 125% / 150% 与奇数尺寸的坐标映射有纯几何回归，但真实多 DPI 显示器对齐仍需 Windows 真机检查。受保护内容可能无法截图或显示为黑色，不尝试绕过系统限制。
- macOS 的历史验收和本机 Windows 跨目标 `cargo check` 不能代替 Windows 10 / 11 的实际运行。具体 CI 成功与测试数量以所下载提交的运行记录为准。
