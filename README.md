# 模拟输入助手（模拟输入助手 / Paste2Typing）

一个跨平台的「剪贴板 → 模拟键盘输入」小工具：自动监听系统剪贴板，把文本以逐字符敲击的方式输入到当前窗口，也可以把常用文本按分组保存、随时复制或一键模拟输入。

- 桌面 GUI，基于 Rust + [egui/eframe](https://github.com/emilk/egui)，Windows / macOS 体验一致
- 全局快捷键：剪贴板输入、模拟输入选中项、紧急停止（默认 F10 / F11 / F12，可自定义）
- 剪贴板历史 + 常用文本分组管理（分组筛选、搜索、一键复制）
- 输入前自动最小化自身并把焦点交还给上一个应用，输入结束自动恢复
- macOS 提供完整的权限引导（辅助功能 / 设备控制和数据访问、输入监控）

---

## 目录

- [功能特性](#功能特性)
- [界面说明](#界面说明)
- [安装与运行](#安装与运行)
- [macOS 权限说明（重要）](#macos-权限说明重要)
- [常用文本分组](#常用文本分组)
- [从源码构建](#从源码构建)
- [自动发布到 GitHub Releases](#自动发布到-github-releases)
- [项目结构](#项目结构)
- [常见问题](#常见问题)

---

## 功能特性

| 模块 | 说明 |
| --- | --- |
| 剪贴板历史 | 自动监听剪贴板变化并去重保存，支持搜索、复制、一键模拟输入、单条删除与全部清空 |
| 常用文本 | 按「分组」保存高频文本，支持分组筛选、搜索、新建分组、复制、编辑、删除 |
| 全局快捷键 | 三个全局热键可在「偏好设置」中重新录制；macOS 走 `CGEventTap`，Windows 走 `RegisterHotKey` |
| 模拟输入 | 逐字符模拟键盘敲击，支持 Unicode、换行与 Tab，可配置启动倒计时与按键间隔 |
| 焦点管理 | 输入前最小化自身并激活上一个前台窗口（Windows 走 HWND，macOS 走 `NSRunningApplication`） |
| 提示音 | 输入结束播放系统提示音（Windows `MessageBeep`，macOS `NSBeep`），可关闭 |
| 单实例 | 同一时间只运行一个实例，重复启动会唤醒已运行的窗口 |

## 界面说明

应用分三个页签：

- **剪贴板历史**：顶部搜索框 + 卡片列表，右侧按钮为「输入 / 复制 / 删除」，双击卡片直接模拟输入。
- **常用文本**：搜索框下方是分组筛选标签（带条目数量，如 `全部分类 · 3`、`个人 · 1`），右侧按钮为「输入 / 复制 / 编辑 / 删除」。
- **偏好设置**：全局快捷键、模拟输入参数（倒计时、按键间隔）、外观与偏好、macOS 权限状态。

底部状态卡片会显示当前状态、快捷键速查与进行中的输入进度。

## 安装与运行

### Windows

1. 下载 Release 中的 `paste2typing-windows-x64.zip`，解压得到 `paste2typing.exe`。
2. 双击运行（GUI 程序，无控制台窗口）。
3. 如需全局快捷键被其他软件占用，可在「偏好设置」中重新录制组合键。

### macOS

1. 下载 Release 中的 `paste2typing-macos-arm64.zip`，解压得到 `模拟输入助手.app`，拖入「应用程序」。
2. 首次启动会弹出系统的权限引导，按提示在「系统设置 → 隐私与安全性」中授权。
3. 若提示「已损坏，无法打开」，执行：
   ```bash
   xattr -dr com.apple.quarantine "/Applications/模拟输入助手.app"
   ```

## macOS 权限说明（重要）

macOS 27 起，原「辅助功能」被重命名为「**设备控制和数据访问**」（27.3 之后拆分为「无障碍」与「系统与 App 保护覆盖」）。

| 权限 | 作用 | 缺少时的表现 |
| --- | --- | --- |
| 设备控制和数据访问 / 辅助功能 | 监听全局按键、模拟键盘输入 | 全局快捷键无效、无法模拟输入 |
| 输入监控 | 监听其他应用期间的键盘输入 | 全局快捷键可能无法触发 |

应用内置引导：侧栏与「偏好设置」会显示权限状态，并提供「请求授权」「打开设置」「重新检测权限」按钮；授权完成后**无需重启**，热键会自动恢复。

> **更新后提示要重新授权？**
> macOS 把系统权限绑定到应用的**代码签名**。如果每次更新都用 ad-hoc 签名（`codesign -s -`），签名哈希会变，系统就认为是新应用。
> 本项目在 macOS 上用**固定的自签名证书** `P2T Local Code Signing` 签名（见 `scripts/sign_macos_app.sh`），只要不更换证书、不改 Bundle ID，更新后权限就会保留。
> 首次从 ad-hoc 切换到固定证书时需要重新授权一次。

## 常用文本分组

- 分组在「新增 / 编辑常用文本」弹窗里选择：可直接点已有分组标签，或点「+ 新建分组」后输入新的分组名。
- 在某个分组筛选状态下点击「+ 新增文本」，会自动预选该分组。
- 分组筛选与搜索框可以叠加使用，右上角可一键「清除筛选」。

## 从源码构建

环境要求：Rust 1.96+（推荐通过 [rustup](https://rustup.rs) 安装）。

```bash
# macOS (Apple Silicon)
cargo build --release --target aarch64-apple-darwin

# macOS 应用包（生成 dist/模拟输入助手.app，含图标与签名）
./scripts/package_macos_app.sh

# Windows (在 macOS 上交叉编译，需要 rustup target + mingw-w64)
brew install rustup mingw-w64
rustup target add x86_64-pc-windows-gnu
./scripts/build_windows.sh      # 产物 target/x86_64-pc-windows-gnu/release/paste2typing.exe

# 测试
cargo test --target aarch64-apple-darwin
```

Windows 交叉编译产物默认是 GNU 版，运行时需要 `libgcc_s_seh-1.dll` 与 `libwinpthread-1.dll`（可用 `-C target-feature=+crt-static` 静态链接）。GitHub Actions 上则使用 `windows-latest` 直接构建 MSVC 版。

## 自动发布到 GitHub Releases

仓库已内置两个工作流：

| 文件 | 作用 |
| --- | --- |
| `.github/workflows/ci.yml` | 推送 / 提 PR 时在 macOS 与 Windows 上编译检查（并跑测试） |
| `.github/workflows/release.yml` | 推送 `v*` 标签时构建 macOS 与 Windows 产物并上传到 Releases |

发布步骤：

```bash
# 1. 确保已推送到 GitHub
git init && git add -A && git commit -m "chore: 初始提交"
git remote add origin https://github.com/<你的账号>/<仓库名>.git
git push -u origin main

# 2. 打标签触发发布
git tag v1.0.0
git push origin v1.0.0
```

工作流会：

1. 在 `macos-14` 上构建 `aarch64-apple-darwin`，用 `scripts/package_macos_app.sh` 打出 `.app` 并压缩；
2. 在 `windows-latest` 上构建 `x86_64-pc-windows-msvc`（Windows 自带 `rc.exe`，图标与版本信息会自动嵌入）并压缩；
3. 在 `publish` 任务中用内置的 `GITHUB_TOKEN` 调用 `gh release create` 创建 Release 并上传两个压缩包。

也可以在 Actions 页面手动触发（`workflow_dispatch`），填入要发布的 tag 名称。

> 权限说明：工作流使用默认的 `GITHUB_TOKEN`，无需配置 Secrets；`permissions: contents: write` 已在 `release.yml` 中声明。
> 若想换成正式签名，把固定证书放入仓库 Secrets 并在 workflow 中改用 `codesign` 指定身份即可。

### 本地一键发布（GitHub 或自建 Gitea）

如果不想依赖 CI，也可以用脚本在本地构建并上传：

```bash
# 发布到 GitHub（需要已安装并登录 gh CLI：brew install gh && gh auth login）
./scripts/release.sh 1.0.0 github

# 发布到自建 Gitea（当前仓库 origin 即为 Gitea）
export GITEA_URL=http://192.168.88.8:3000
export GITEA_TOKEN=<你的 Gitea 访问令牌>
./scripts/release.sh 1.0.0 gitea
```

脚本会依次构建 macOS `.app` 与 Windows `exe`，压缩到 `dist/`，然后创建 Release 并上传附件。
自建 Gitea 也支持 Actions：把 `.github/workflows/` 复制到 `.gitea/workflows/` 并用 Gitea Runner 执行即可（语法兼容，鉴权换成 Gitea 的 `secrets`）。


## 项目结构

```
src/
├── main.rs            # 入口：窗口、图标、单实例
├── app.rs             # UI（三个页签、弹窗、组件）
├── hotkey.rs          # 快捷键格式化与 VK 映射
├── models.rs          # 设置 / 历史 / 常用文本数据模型
├── store.rs           # 本地持久化（settings.json / history.json / snippets.json）
├── theme.rs           # 亮暗主题配色
├── typing.rs          # 模拟输入任务调度
├── fonts.rs           # 中文字体
└── platform/
    ├── mod.rs         # 按目标平台分发
    ├── windows.rs     # Win32：RegisterHotKey / SendInput / HWND 焦点
    ├── macos.rs       # CoreGraphics：CGEventTap / CGEventPost / NSRunningApplication
    └── other.rs       # 其他平台的空实现
scripts/
├── build_windows.sh        # macOS 上交叉编译 Windows
├── package_macos_app.sh    # 打包 .app（图标、Info.plist、签名）
├── sign_macos_app.sh       # 用固定证书签名，保证权限不失效
└── release.sh              # 一键构建并发布到 GitHub / Gitea Releases
```

数据保存在：

- Windows：`%APPDATA%\Paste2Typing`
- macOS：`~/Library/Application Support/Paste2Typing`

## 常见问题

**Q：macOS 上快捷键没反应？**
检查「偏好设置 → 设备控制和数据访问（辅助功能）」与「输入监控」是否已授权，然后点「重新检测权限」。

**Q：模拟输入时目标窗口没获得焦点？**
应用会在输入前把焦点交还上一个前台窗口；若系统未记录到前台应用，可手动切到目标窗口后等待倒计时结束。

**Q：更新后一定要重新授权吗？**
使用固定自签名证书签名就不会；更换证书或改 Bundle ID 会导致系统重新登记。

**Q：Windows 上快捷键被其他软件占用？**
在「偏好设置」里换一组组合键；注册失败时侧栏会提示冲突。

---

作者：无名氏 · 基于 Rust + egui 构建
