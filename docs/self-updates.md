# Koharu 桌面更新维护指南

## 用户如何升级

本分支原来的 `0.127.3` 没有更新器。首次安装请使用 [dev-latest 发布说明](https://github.com/soluna/koharu/releases/tag/dev-latest) 中当前版本的 Windows x64 安装包或 Apple Silicon DMG。发布页保留了历史文件，按说明里的链接选择当前版本。

发布构建启动时静默检查一次。有新版时标题栏显示下载图标。用户也可以选择「帮助 → 检查更新」，查看两个版本号和发布说明。关闭项目、等任务结束后点「下载更新」。签名校验通过后再点「安装并重启」。选择「稍后」会释放本次更新资源，再次更新需要重新检查和下载。检查、下载或安装失败时可重试或打开发布页。

## 发布一次更新

1. 审阅要发布的 `main` 提交及工作流。确认 Actions 中的 `TAURI_SIGNING_PRIVATE_KEY` 和 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` 属于本分支的更新公钥。日常构建、项目目录和 Windows 本地构建机均不需要这些密钥。
2. 在 [Release Dev Build](https://github.com/soluna/koharu/actions/workflows/release-dev.yml) 对 `main` 手动运行，填写面向用户的 Markdown 发布说明。留空时使用提交标题。也可在已登录 GitHub CLI 的环境中执行下面的命令，将引号内的内容换成本次说明。

   ```sh
   gh workflow run release-dev.yml --repo soluna/koharu --ref main -f notes='本次更新的主要变化与使用注意事项'
   ```

3. 等待 Windows、macOS 和发布作业均成功。核对 [更新清单](https://github.com/soluna/koharu/releases/download/dev-latest/latest.json) 的版本和两个下载地址。首次发布前此链接会返回 404。保留上一次成功构建的安装包，用它验收下次升级。

普通推送不会发布更新。`v*` 标签推送会单独创建手动安装的版本，不改动 `dev-latest`。只有 `soluna/koharu` 的 `main` 手动构建会生成更新签名。该渠道跟随发布者选择发布的开发版，客户端只接受更高的 SemVer 版本。

## 文件和版本的归属

| 位置 | 职责 |
| --- | --- |
| [桌面入口](../crates/koharu-desktop/src/lib.rs)、[Tauri 配置](../crates/koharu/tauri.conf.json)、[主窗口权限](../crates/koharu/capabilities/default.json) | 注册更新插件，固定本仓库的 HTTPS 清单地址和公钥。保留 `requireSignedVersion`。主窗口分别调用检查、下载和安装。 |
| [Updater](../packages/koharu/components/app/Updater.tsx) 和 [TitleBar](../packages/koharu/components/app/TitleBar.tsx) | 合并并发检查，管理弹窗及插件资源。安装前复查桌面当前项目、界面查询状态、任务、传输和智能体状态。调试模式通过帮助菜单检查。 |
| [构建工作流](../.github/workflows/release-dev.yml) | 两个平台共用一次解析的版本、日期和提交。用相同的配置覆盖编译及打包版本。仅在打包步骤传入签名密钥。只有发布作业有仓库写权限。 |
| [发布脚本](../.github/release.py) | 用应用内公钥验签并核对签名中的文件名和版本。校验 GitHub 资产的 SHA-256 和可下载性，再切换清单和更新发布说明。 |

例如工作区版本 `0.127.3` 对应 `0.127.4-dev.<运行序号>.<尝试序号>`。先把补丁号加一，确保开发版高于已发布的 `0.127.3`。修改工作流名称、计数规则或工作区版本前，先比较线上版本，避免版本倒退。重跑失败的发布作业会使用已生成的版本和文件，重新构建整套任务会生成新的尝试序号。

| 清单键 | 手动安装 | 应用内更新 |
| --- | --- | --- |
| `windows-x86_64` | `Koharu_<版本>_x64-setup.exe` | 同一 NSIS 文件及其 `.sig` |
| `darwin-aarch64` | `Koharu_<版本>_aarch64.dmg` | Tauri 签名的 `Koharu.app.tar.gz` 及其 `.sig`，上传时添加版本号和架构 |

Tauri 签名覆盖安装包内容和版本。清单和发布说明由 GitHub HTTPS 提供。Windows 系统代码签名和 Apple 公证需要额外的证书及发布流程。

## 失败处理与恢复

- 构建、签名、摘要或链接验证失败时，保留现有 `latest.json`。先检查失败步骤。同名文件可复用，摘要不同会终止发布。不要强制覆盖历史包。文件不一致时，修复后从 `main` 发起新一轮构建。
- GitHub 的两次资产改名之间可能短暂返回 404。脚本先把原清单改为 `previous-<旧版本>.json`，新清单改名失败时尝试恢复。若作业中断，先确认线上是否已有有效的 `latest.json`。若缺失，检查上一份清单引用的安装包仍可用，再将它改回 `latest.json`。不要删除仍被清单引用的安装包。
- 清单切换成功后，若更新标签或发布说明失败，先核实公开清单实际指向的版本，再修正标签和说明。已安装问题版本的用户不会自动降级。回退代码时发布更高版本的修复包。
- 加密私钥和独立口令需在仓库外分别备份。不要将密钥写入源码、日志、构建缓存或项目环境文件。若无法再用原密钥签名，旧客户端无法信任新密钥，需要手动安装经核实的新版。密钥泄露时停止发布并处理泄露凭据。

## 接手时如何验收

在仓库根目录用 `cargo gc check --locked -p koharu` 检查桌面接线。界面回归在 `packages/koharu` 下执行 `bun run test tests/components/updater.test.tsx tests/components/editor-components.test.tsx tests/lib/localization.test.ts`。用 `actionlint .github/workflows/release-dev.yml` 检查工作流。

用独立的调试应用、临时用户目录和一次性密钥测试失败路径。只在调试进程的 `TAURI_CONFIG` 中指定本地清单与测试公钥。macOS 通过 LaunchServices 重启时也要保持测试用户目录。不要将调试端点、测试密钥或跳过验证的配置写入仓库。

验收真实发布时在两个平台分别使用相邻发布版本。确认启动检查不抢焦点，离线时手动重试可用，相同版本和旧版本不触发安装，篡改包和签名版本不符均被拒绝。确认打开项目或运行任务时无法更新。完成下载后应再次等待确认，安装后核对版本、项目重开和再次检查结果。Windows 还需核对 NSIS 安装目录内已有项目和模型文件保留完好。
