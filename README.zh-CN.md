<h1 align="center">Koharu（soluna 分支）</h1>

<p align="center">基于 <b>Rust</b> 的增强版 AI 漫画翻译器 —— 支持通用多端点 LLM 配置、原文/译文并排对照与全局默认排版策略。</p>

<p align="center">
  <a href="README.md">English</a> | <b>简体中文</b>
</p>

<p align="center">
  <a href="https://github.com/soluna/koharu/releases">下载发行版</a> ·
  <a href="https://github.com/soluna/koharu/issues">问题反馈</a> ·
  <a href="https://github.com/koharu-rs/koharu">上游项目 (koharu-rs/koharu)</a>
</p>

> [!NOTE]
> 本仓库基于 [**koharu-rs/koharu `v0.127.3`**](https://github.com/koharu-rs/koharu/releases/tag/0.127.3)（`MIT OR Apache-2.0`）派生维护。完整保留上游版权与双协议声明。本版可打开包括 1.4.0 在内的旧版 1.x 工程。首次成功写入会将 `.khr` 升级到 **1.8.0**。需要回到旧版时，请先保留工程副本。

---

## 本分支新增特性

| 模块 | 相比上游 `v0.127.3` 的增强 |
| --- | --- |
| **通用多端点 LLM 配置** | 支持添加任意数量的 API 端点，覆盖 **OpenAI Chat / Responses、Anthropic、Gemini、各类中转站与本地服务**（Ollama / LM Studio）；支持手动输入任意 Model ID、自定义请求头与 Session Key 注入（Header / Body，适配 OpenCode Go 等）、拉取 `/models` 模型列表及保存前 Ping 连通性测试；内置本地 GGUF 模型收拢为可折叠分组；完整保留上游 4 个账号登录（**ChatGPT、GitHub Copilot、Grok、Google Antigravity**）。 |
| **原文/译文并排对照** | 在编辑画布左侧一键开关并排原文预览窗格，实时跟随画布的平移、缩放与旋转，与上游「按住快捷键临时看原图」互补共存。 |
| **项目术语表、中文标点规范化与单项目翻译配置** | 通过旁路文件 `<project>.khr.translation.json` 保存单项目术语表、文风预设（默认 / 自然口语 / 忠实原文 / 轻小说）、敬称与拟声词策略（「保留原文」会跳过 SFX 区块）、项目指令及中文标点规范。支持专有名词候选发现、按当前页优先注入提示词、预览式单次遍历批量应用术语与可撤销的中文标点规范化。 |
| **整章续做** | 可以告诉内置 Agent 或 [MCP 客户端](.agents/skills/koharu-manga/references/batch-recovery.md)「继续翻这一章，先列出要补的步骤，保留第 3 页的手排」。重新打开项目后，可按文字块补识别、翻译和去字。保留决定、拟声词旁注和已确认无字的页面随项目保存。 |
| **排版与批量操作补集** | 在上游 `v0.127.3` 原生 `Kernel × Script` 字体映射、拖拽/滚轮实时调字号行高字距描边、样式预设库、查找替换与自由透视变形基础上，补齐：**全局默认排版策略**（方向、对齐、行高、字距〔千分之一 em〕、气泡内边距、描边策略及默认色/宽）、**一键整页重排**（单步可撤销、不调 LLM）、**框适应/锚点/内边距**调节、**精确旋转角度**（兼容 3×3 透视矩阵）、**块级「保留原文」开关**（隐藏区块且保留译文/修图数据）与**应用样式到本页**。 |
| **应用内签名更新** | Windows x64 和 Apple Silicon 版启动时只检查本仓库的 [dev-latest 发布页](https://github.com/soluna/koharu/releases/tag/dev-latest)，也可通过「帮助 → 检查更新」手动检查。下载后会校验安装包和签名中的版本号，由你确认安装并重启。[发布维护指南](docs/self-updates.md) |

---

## 核心功能（继承自上游 `v0.127.3`）

- **多格式工程管理**：支持导入 PNG、JPEG、WebP、AVIF、JPEG XL、CBZ、CBR、PDF；支持导出上述图片格式、CBZ、PDF 及分层可编辑 PSD（`craft-psd`）。
- **版面检测与 OCR**：自动识别分镜、气泡、对白与拟声词并生成字形蒙版；支持 **PaddleOCR-VL 1.8（漫画微调版）**、Manga OCR AR、Baberu OCR、Hayai OCR。
- **图像修复（Inpaint）**：内置 **LaMa**、**FLUX.3 Image Klein**、**Qwen-Image 2.1 Turbo / Uncensored**、Ideogram 4.6。
- **本地与云端大模型**：支持本地 GGUF 翻译模型（Index-Translate、PLaMo 3 Translate、Sakura 14B、Qwen 3.5/3.6/3.8、Gemma 4、Muse Glimmer 1.5 等）、账号订阅登录及通用自定义端点配置。
- **GPU 画布与精排**：`Kernel × Script` 字体矩阵、竖排 CJK 与 RTL 排版、实时拖拽排版参数、Saved Styles、标尺/网格吸附、自由透视变形文字、查找与批量替换、多选右键菜单。
- **Agent 与 MCP**：内置智能体工作流与本地 MCP 服务。

---

## 硬件加速

- **CUDA**（Windows / Linux）：NVIDIA Turing 及以上显卡（兼容 CUDA 13.0+ 驱动）。
- **ROCm / HIP**（x86-64 Windows / Linux）：受支持的 AMD 显卡。
- **Metal**（macOS）：Apple Silicon Mac。
- **Vulkan**（Windows / Linux）：通用兜底后端（部分模型可能回退至 CPU）。

---

## 安装说明

请从 [dev-latest 发布说明](https://github.com/soluna/koharu/releases/tag/dev-latest) 中的链接下载当前版本。使用本分支 `0.127.3` 或更早版本的用户需要先手动安装一次。以后在应用内更新时，请先关闭项目，等正在运行的任务完成后再下载。

- **Windows x64**：`*-setup.exe`（NSIS 安装包）
- **macOS Apple Silicon（ARM64）**：`*.dmg`

> [!TIP]
> GitHub Actions 构建的 macOS 安装包未进行 Apple 签名公证。若拖入 `/Applications` 后提示「已损坏」或「无法验证开发者」，在终端执行：
> ```bash
> xattr -cr /Applications/Koharu.app
> ```

---

## 从源码构建

### 环境依赖
- **Rust**（2024 edition，`1.97+`）
- **Bun**（`1.4+`）
- **CMake**
- **NASM**（Windows 与 Linux 上编译 AVIF x86 汇编所需）
- **Linux 系统依赖**（Ubuntu 24.04）：`libgtk-4-dev build-essential llvm curl wget file libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev nasm`

### 常用命令
```bash
git clone https://github.com/soluna/koharu.git
cd koharu
bun install
bun run dev         # 开发模式
bun run tauri build # 构建生产安装包
```

若修改了 Rust 侧 Tauri 命令签名或类型，需重新生成 TypeScript IPC 绑定：
```bash
cargo run -p koharu-desktop --bin ipc
bun x oxfmt packages/ipc/src/protocol.ts
```

---

## 隐私与本地优先

- **默认无遥测**：除非在编译时显式传入 `SENTRY_DSN`，否则不会向任何服务器发送崩溃报告或遥测数据。
- **凭据加密存储**：API Key 与登录凭据仅保存在本地加密文件 `secrets.age` 中（由系统钥匙串保护），不会写入源码或发往你所配置端点以外的第三方。
- **本地优先推理**：检测、OCR、修图及本地 GGUF 翻译均在本地运行；仅在你主动配置并选中云端端点或订阅账号时才会发起远端请求。

---

## 许可协议与致谢

本项目采用 **MIT 协议**（[LICENSE-MIT](LICENSE-MIT)）或 **Apache 2.0 协议**（[LICENSE-APACHE](LICENSE-APACHE)）双重许可，可任选其一使用。

核心架构、视觉/机器学习管线、渲染引擎及上游功能均由 **Mayo Takanashi** 与 [**koharu-rs/koharu**](https://github.com/koharu-rs/koharu) 社区贡献者开发维护。各机器学习模型与字体遵循其各自上游许可协议。
