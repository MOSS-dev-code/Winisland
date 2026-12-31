# WinIsland

WinIsland 是一款面向 Windows 的 Dynamic Island（灵动岛）桌面应用，使用 Rust 编写。它把正在播放的媒体、实时歌词、音频频谱、小组件和提醒集中到屏幕顶部的可展开浮层中，并提供带有语音、记忆与桌面操作能力的助手 **550W·MOSS**。

当前源码版本：**1.1.0**。

## 功能特性

- **媒体与桌面外观**：通过 Windows SMTC 显示歌曲信息并控制播放，支持在线或本地 LRC 歌词、实时频谱、媒体封面背景，以及毛玻璃、液态玻璃等外观样式。波点音乐缺少系统媒体会话时，可从其本地播放状态和歌单信息生成媒体卡片并响应播放控制。
- **550W·MOSS 助手**：支持点击文字对话、长按说话和自定义唤醒词；接入 OpenAI 兼容或 Anthropic Messages 兼容的 AI 接口，可由你自行选择服务、模型与提示词。
- **语音与声纹**：内置离线语音前端、语音活动检测（VAD）、唤醒词识别和 SenseVoice 语音识别；录制声纹后，可要求先在本机完成声纹验证，再进入语音识别和对话。
- **附件、工具与记忆**：对话可携带图片和文档附件；助手可按授权使用媒体查询与进度跳转、剪贴板、待办等工具，并把对话提炼为保存在本机的紧凑设备记忆。网页搜索与抓取要求当前 API 主机支持 DeepSeek Search/Fetch 兼容接口并填写 API 密钥，可能产生相应费用。
- **提醒与效率插件**：除日历、计时器和小组件外，内置待办、番茄时钟、久坐提醒和喝水提醒。提醒间隔、时长与启用状态可在插件设置中调整，待办同时可被助手调用。小组件库还提供会随听歌、游戏、专注和夜间休息等状态变化表情与动作的萌宠。
- **550W·MOSS 任务与本地 Agent**：本地 Agent 可配置多个工作目录，读写工具与设备记忆会覆盖全部工作目录，命令默认在第一个工作目录执行。开启“新对话保留执行任务”后，新消息不会取消正在执行的任务，旧任务会在后台继续并把结果写回对话记录。
- **自动电脑操作**：助手可读取获授权应用的界面元素，在配置支持图片输入的模型后查看窗口截图，并在应用内执行点击、输入等操作。每个应用首次使用时单独确认；真实鼠标的移动、点击、拖拽与滚轮始终不可用，键盘系统输入仍可按需授权。蓝色虚拟指针和窗口边框只提供操作动画反馈，不移动真实鼠标。此功能仅支持 Windows 11 x64。
- **页面与提醒个性化**：可调整灵动岛尺寸、位置、字体、背景、歌词来源和更新间隔；可拖动排列或隐藏页面，并可选择录音时的橙点提示、系统音量与亮度浮层、复制链接和地点后的智能提示。启用全屏自动隐藏后，隐藏操作会等待灵动岛回到静止的紧凑状态。
- **自动更新**：独立的 `WinIslandUpdater` 负责检查、校验与安装更新。它使用 Ed25519 校验签名清单、校验更新归档，并借助备份与事务日志回退未提交的替换失败或异常中断；更新已提交但主程序重启失败时不会回滚，而是保留已安装版本并提示手动启动。

## 安装

预编译安装包和更新包通过本仓库的 [Releases](https://github.com/MOSS-dev-code/Winisland/releases) 发布；请以发布页实际提供的资产与安装说明为准。

安装程序会把本 `README.md` 与 `LICENSE` 一并安装到应用目录。

运行环境要求：

- 64 位 Windows，具备可用的 Direct3D 12 图形环境。
- 自动电脑操作仅支持 Windows 11 x64。
- 正式发布包包含语音识别所需的模型与库；从源码构建时，相关权重不随 Git 仓库分发，详见下一节。

## 从源码构建

### 环境准备

1. 安装支持 Rust 2024 edition 的 Rust 工具链（含 Cargo）与 MSVC C++ 构建工具。
2. 准备可正常工作的 Direct3D 12 显卡驱动。
3. 如需构建完整发行包，还需要投放对应资源：电脑操作组件位于 `resources/cua` 与 `resources/cua-animator`；语音模型需放在 `resources/lingosoul/models`（该目录被 `.gitignore` 排除，默认不随源码分发）；sherpa-onnx 原生语音运行库由 `packaging/Prepare-SpeechRuntime.ps1` 下载并校验。

### 构建命令

在仓库根目录执行：

```powershell
cargo build --release --workspace
```

构建完成后，主程序为 `target\release\WinIsland.exe`，更新程序为 `target\release\WinIslandUpdater.exe`。仅调试界面时可使用：

```powershell
cargo run --release
```

本仓库源码检出默认不包含被 `.gitignore` 排除的语音权重。`build.rs` 会在 `resources/lingosoul/models` 存在时把这些文件复制到构建输出；目录缺失时普通 Cargo 构建仍可完成，但内置语音功能不可用。需要使用语音能力时，请使用完整发行包，或自行准备模型文件并按发行流程补齐。`packaging/Prepare-SpeechRuntime.ps1` 只负责下载、校验 sherpa-onnx 原生运行时，不下载语音模型；它依赖 `gh` 访问上游运行时发布页，普通应用构建不需要执行它。

### 发布与更新打包

仓库内的 [packaging/installer/Build-Installer.ps1](packaging/installer/Build-Installer.ps1) 用于构建安装程序，[tools/updater/Publish-UpdatePackage.ps1](tools/updater/Publish-UpdatePackage.ps1) 用于生成更新归档、清单与签名。它们供发布维护使用，可能需要 Inno Setup、签名证书或更新签名私钥；私钥和密码不应提交到仓库。

## 使用说明

- 启动 `WinIsland.exe` 后，灵动岛显示在屏幕顶部。点击可展开，滚动或点击底部圆点可切换页面；托盘菜单提供显示、隐藏、设置、重启、退出和新手引导。
- 默认可用 `Ctrl + Alt + H` 快速隐藏或显示灵动岛。在收起状态下上滑可手动隐藏；在设置中开启右键拖动后，可移动灵动岛的位置。
- 打开“设置 → 550W·MOSS”，先开启“启用 550W·MOSS”，再填写接口地址、模型和 API 密钥后即可使用助手。该功能默认未启用，接口与密钥默认留空。可在同一页设置唤醒词、声纹、设备记忆以及媒体、剪贴板、网页、自动电脑操作等权限。
- 自动电脑操作会为每个应用单独弹出授权确认；允许后还会再次询问是否记住该应用，确定后后续助手会话自动允许，取消则仅对当前会话有效。截图与操作动画可分别控制，真实鼠标输入不会被启用；需要长期信任某个应用时可以记住，否则请选择不记住。
- 在“设置 → 通用”的“更新”区域点击“立即检查”可手动检查更新。自动更新按设置的间隔运行；若更新服务或发布资产不可用，手动检查会报告失败原因，自动检查只记录日志并保留当前版本。

## 项目结构

| 路径 | 说明 |
| --- | --- |
| `src/` | 应用编排、灵动岛绘制、媒体与助手交互、托盘以及设置界面 |
| `crates/winisland-core/` | 与平台无关的领域模型、配置与持久化 |
| `crates/winisland-platform/` | 操作系统能力契约，包含媒体、音频、电脑操作等接口 |
| `crates/winisland-platform-windows/` | Win32、SMTC、媒体回退读取、电脑操作侧车集成等 Windows 实现 |
| `crates/winisland-render/` | 基于 D3D12 与 Skia 的渲染及 SkSL 着色器 |
| `crates/winisland-lingosoul/` | 550W·MOSS 的语音前端、对话轮次、附件、工具、记忆和声纹 |
| `crates/winisland-builtin-plugins/` | 日历、计时器、待办、番茄时钟、久坐提醒、喝水提醒等内置插件 |
| `crates/winisland-plugin-api/`、`winisland-plugin-host/`、`winisland-plugin-package/` | 插件 ABI v2、宿主服务以及插件的校验与安装 |
| `crates/winisland-updater/` | 独立的更新下载、签名校验、暂存安装与回退实现 |
| `resources/`、`packaging/`、`tools/` | 界面与许可资源、身份与安装包脚本、更新发布工具 |

更详细的模块边界与开发约定见 [AGENTS.md](AGENTS.md) 和 [.agents/ARCHITECTURE.md](.agents/ARCHITECTURE.md)。

## 隐私与权限

- 唤醒词、VAD、离线语音识别与声纹特征在本机处理；声纹只保存在这台电脑。开启声纹验证后，未通过验证的声音不会交给 AI。
- 使用助手对话、附件或设备记忆提炼时，相应文本、图片或相关记忆会发送到你配置的 AI 服务；网页工具同样使用你配置的接口，并可能产生服务费用。
- 启用助手后，设备记忆、对话结束后的自动提炼和电脑索引默认开启。自动提炼会在一段对话连续约 10 分钟没有后续消息时，将相关对话交给已配置的 AI 服务提炼；电脑索引每 24 小时读取常用文件夹、磁盘根目录和开始菜单中的文件夹与应用名称，不读取文件内容。以上功能均可在“设置 → 550W·MOSS”中关闭，记忆可随时清除。
- 应用配置位于 `~/.winisland/config.toml`，记住的自动电脑操作授权位于 `~/.winisland/cua-permissions.json`；助手配置、`history.jsonl`、`memory.json`、`voiceprint.json` 与提示词目录 `prompts/` 位于 `~/.winisland-lingosoul/`。这些文件位于仓库目录之外；其中 API 密钥以明文保存在本机 TOML 配置文件中，请妥善保护 Windows 账户和这些文件，不要上传或分享配置。也请勿在对话中保存密码、令牌或密钥。
- 自动电脑操作、截图与系统输入均受设置和运行时授权约束。使用前请确认目标应用与数据范围，并遵守适用法律及第三方软件条款。
- 第三方组件的许可与声明位于 `resources/licenses/` 及各组件目录，随发行包一并分发。

## 贡献

欢迎通过 Issue 反馈问题或提交 Pull Request。开始前请阅读 [AGENTS.md](AGENTS.md) 中的开发约定；提交代码前请在仓库根目录运行：

```powershell
cargo fmt --all
cargo clippy --workspace -- -D warnings
```

本项目沿用“不添加单元、集成、快照或 UI 自动化测试”的约定，请以格式检查、Clippy 和实际运行验证你的改动，并在说明中列出未验证的范围。

## 来源与许可

本项目基于 Winisland 的 `<Winisland>` 修改而来，原作者版权归 Winisland 所有(原项目仓库:https://github.com/WinIslandProject/WinIsland/releases)
原项目采用 GNU General Public License v3.0，本项目同样以 GPL-3.0 发布。

## 我的修改

- 新增功能：新增待办、番茄时钟、久坐提醒、喝水提醒内置插件；为 550W·MOSS 新增图片与文档附件、设备记忆、网页搜索与抓取、离线声纹验证、语音波形反馈及自动电脑操作，并把工具调用轮数上限从 12 轮扩展到 64 轮；本地 Agent 支持多个工作目录并自动迁移旧单目录配置；助手可在开启“新对话保留执行任务”时让旧任务在后台继续运行；新增随听歌、游戏、工作、视频、夜晚和闲置状态变化的活动感知萌宠小组件；新增波点音乐在缺少 SMTC 时的本地媒体状态回退与进度条跳转；新增带 Ed25519 验签、归档校验、事务日志与回滚的独立更新器。
- 重构模块：将原先内嵌在 `src/utils/updater.rs` 中的更新下载与安装流程迁移为独立的 `winisland-updater` crate 和 `WinIslandUpdater` 子进程，主程序改为负责调度与反馈；将原先只处理剪贴板链接的 `src/ui/compact/link.rs` 重构为 `clipboard` 与 `location` 模块，分别负责统一提示交互和本地地点识别。
- 修复问题：修复设置页小组件预览中，跨格组件内部的网格间隙使悬停高亮被清除并重新开始的问题；修复插件横向滚动区域滚动滚轮时误切页面的问题；修复不支持进度跳转的 SMTC 会话仍向插件宣告跳转能力的问题；修复音频会话在 AUMID 不匹配时无法关联的问题，并回退为按可执行文件名匹配。

完整修改记录见 commit 历史。

本项目以 GNU General Public License v3.0 发布，完整条款见 [LICENSE](LICENSE)。该文件保留了原项目许可，并加入 MOSS-dev-code 的版权声明。
