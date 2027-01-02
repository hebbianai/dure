<div align="center">

<a href="https://www.dureai.dev/">
  <img src="media/dure-logo.png" alt="Dure" width="88" height="88" />
</a>

# Dure

### 所有 AI 智能体，<br>汇聚于一款应用。

Claude Code、Codex、Antigravity、Gemini、Cursor、Grok Build 以及你的所有账号，尽在一处。<br>
像聊天一样分配任务，交给主控智能体协调推进，桌面端、服务器与 iPhone 无缝衔接。

**[下载 macOS 版](https://www.dureai.dev/download/mac/)** &nbsp;·&nbsp; [官网](https://www.dureai.dev/) &nbsp;·&nbsp; [文档](https://docs.dureai.dev/cn/introduction) &nbsp;·&nbsp; [智能体入门指南](https://www.dureai.dev/start.md) &nbsp;·&nbsp; [X](https://x.com/hebbianai_) &nbsp;·&nbsp; [Discord](https://discord.gg/aTuRV6DXhb)

<sub>Apple Silicon · Linux 测试版 · iPhone 应用 · 沿用你的编程智能体 CLI 和账号</sub>

[English](../../README.md) · [한국어](README.ko.md) · **简体中文** · [日本語](README.ja.md) · [Español](README.es.md) · [Français](README.fr.md) · [Português](README.pt.md)

<br>

<a href="https://docs.dureai.dev/cn/introduction">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="media/work-dark.png" />
    <img src="media/work-light.png" alt="Dure 的“工作”界面：五种智能体排在同一个列表中，旁边是与其中一个的对话，以及各个 Claude 账号的限额用量列表" width="960" />
  </picture>
</a>

<sub>“工作”界面，由应用自身的界面配合示例项目绘制。<br>智能体、账号、消息和文件均为演示数据；下载版本可能有所不同。</sub>

</div>

## 你能得到什么

### 所有智能体、所有账号，尽在一处

Claude Code、Codex、Gemini CLI 等在同一个列表中并排运行，全部使用你自己的登录。你可以添加自己所有的 Claude Code 和 Codex 账号，为每个智能体选一个，并查看每个账号的限额还剩多少。某个账号用到限额时，把智能体换到另一个账号，同一段对话继续进行。也可以让 Dure 替你切换（测试版）。

[编程智能体与账号 →](https://docs.dureai.dev/cn/providers) · [自动账户恢复 · Beta](https://docs.dureai.dev/cn/providers#查看使用量和限额)

### 像给人发消息一样交代工作

在**工作**（Work）界面选一个智能体，像对同事那样给它写消息：一项任务、一处修改或一个问题。它在自己的会话里干活，并在同一段对话里用结果、问题或文件回复你，你不必待在 AI 说个不停的会话里。它正忙时再发消息，也照样送达。它的审批请求和提问会以卡片形式出现，你可以当场回复；想看全部过程时，用**查看其工作**打开整个会话。

[你如何回复 →](https://docs.dureai.dev/cn/introduction#你如何回复)

### 由智能体管理智能体

给一个智能体定下目标，之后只和它对话。负责人把工作拆成议题，为每个议题在独立的 Git worktree 中启动一个工作智能体，推动它们持续前进，合并通过检查的拉取请求，最后给出一份报告。智能体用的是和你一样的 `dure` CLI。

```sh
# 一个负责人和它的工作智能体：
dure run --provider claude \
  --lead "Close the three open onboarding issues (#118, #119, #121). Cap: 2 workers."

# 在脚本中启动一个智能体：
dure run --provider codex --worktree readme-review \
  "Review the README against the code. Do not change files."

# 智能体有事要告诉你时运行的命令：
dure notify --file ./review.md "The README review is done. Two links are broken."
```

[用负责人智能体带领团队 →](https://docs.dureai.dev/cn/lead-agent-team) · [CLI 运行与计划](https://docs.dureai.dev/cn/cli-and-automation) · [消息与决策](https://docs.dureai.dev/cn/orchestration)

### 用手机或桌面端，无论在哪台机器上

这台 Mac 上的智能体和通过 SSH 连接的服务器上的智能体都在同一个列表里，交代工作的方式也完全一样。用二维码将 iPhone 与 Mac 配对后，在手机上也能这样做：手机会列出你的智能体，打开它们的对话，给它们发送工作，并回复它们的审批请求。通知会写明是哪个智能体、需要什么。

[在手机上使用 Dure →](https://docs.dureai.dev/cn/settings#在手机上使用-dure) · [App Store](https://apps.apple.com/app/id6813029287) · [SSH 设置](https://docs.dureai.dev/cn/remote-and-ssh)

### 同时运行多个智能体，不必盯着一堆终端

智能体会主动来找你。完成了任务、发现了问题或需要你时，它会在**工作**（Work）界面给你写消息：结果、问题或文件。等你回复的智能体排在最前面，你不必四处寻找。

[开始第一个任务 →](https://docs.dureai.dev/cn/quickstart) · [首先看到什么](https://docs.dureai.dev/cn/introduction#首先看到什么)

### 智能体不会停下

退出 Dure、更新它或关掉窗口，智能体都会继续运行；回来时，Dure 会显示它们当前的进度。你可以在这台 Mac 上运行，通过 SSH 在自己的服务器上运行，或在运行 Dure 后端的服务器上运行；在服务器上，Mac 休眠时它们也照常工作。所有智能体都在同一个列表里。

[Dure 的运行方式 →](https://docs.dureai.dev/cn/ways-to-run) · [会话与恢复](https://docs.dureai.dev/cn/session-model) · [SSH 设置](https://docs.dureai.dev/cn/remote-and-ssh)

### 开源，而且归你所有

Dure 免费，并以 Apache-2.0 许可开源。它运行你已经安装的编程智能体 CLI，使用你自己的订阅。无需注册 Dure 账号：模型访问、用量和费用都只在你和提供商之间。

[源码与许可](#开源范围) · [隐私与使用数据](https://docs.dureai.dev/cn/privacy-and-telemetry)

### 终端只需一次点击

**查看其工作**会在对话旁打开智能体自己的会话。**Spaces** 是完整的工作台：拆分窗格并排列在多个桌面和窗口中，用 **⌘N** 为每个任务创建独立的 Git worktree 和分支，在 diff 上逐行评论并发回给智能体。

<a href="https://raw.githubusercontent.com/hebbianai/dure/main/docs/readme/media/workspace-tour.mp4">
  <img src="media/workspace-tour.webp" alt="Dure 将 Claude Code、Codex、Pi 和 shell 排列在六个窗格中，并在 Spaces 中展示项目与会话" width="880" />
</a>

<sub>**[▶ 29 秒了解 Spaces](https://raw.githubusercontent.com/hebbianai/dure/main/docs/readme/media/workspace-tour.mp4)** · 原生应用实录：编程智能体 CLI 在示例项目中真实运行。GitHub 议题列表使用演示数据。</sub>

[Spaces 与窗格 →](https://docs.dureai.dev/cn/spaces-and-panes) · [在 worktree 中并行工作](https://docs.dureai.dev/cn/first-parallel-workflow) · [审查与反馈](https://docs.dureai.dev/cn/review-and-feedback)

## 支持的智能体

**Claude Code · Codex · Pi · OpenCode · Gemini CLI · Kimi Code**

使用已安装的编程智能体 CLI 和现有提供商账号。模型访问、订阅和使用费用仍由各提供商管理。

在所安装的运行时支持时，Claude Code、Codex、OpenCode、Pi 和 Antigravity 提供结构化聊天集成。终端、历史记录、恢复会话和账号功能因提供商而异。 [查看提供商功能 →](https://docs.dureai.dev/cn/providers)

## 安装与平台状态

| 平台 | 当前可用范围 |
| --- | --- |
| macOS · Apple Silicon | [官方下载](https://www.dureai.dev/download/mac/) |
| Windows | 源代码已公开；原生桌面验证和公开安装包尚待完成。 |
| Linux · x86_64, arm64 | 公开测试版：[下载](https://www.dureai.dev/download/#linux) AppImage 或 Debian 软件包，并可在应用内更新。[在 Linux 上安装](https://docs.dureai.dev/cn/install#在-linux-上安装) · [限制](https://docs.dureai.dev/cn/install#linux-测试版的限制) |
| iOS | [App Store](https://apps.apple.com/app/id6813029287)（iPhone；与 macOS 应用配对使用）。 |
| Android · ARM64 | [下载预览版 APK](https://github.com/hebbianai/hebbian-releases/releases/download/android-v0.2.4/Dure_0.2.4_android_arm64.apk) · Android 7.0 及以上，需要最新的 Android System WebView。已通过模拟器验证；尚未完成真机验证。0.1.4 的 **Reset device** 不会删除任何内容：如果用过，请在每台已配对的电脑上打开**设置 → 手机 → 已登记的设备**解除该手机的登记，并从手动添加的服务器上删除它的密钥。 |

源码构建和验证详情见[各平台开发指南](../../CONTRIBUTING.md#platforms)。

### 在 Mac 上开始

1. 在 Apple Silicon Mac 上<strong><a href="https://www.dureai.dev/download/mac/">下载 macOS 版 Dure</a></strong>。打开磁盘映像，将应用拖入<strong>应用程序</strong>文件夹。
2. 安装至少一个受支持的编程智能体 CLI 并登录账号。阅读[安装指南](https://docs.dureai.dev/cn/install)，包括其中的 macOS 安全提示。
3. 在 Dure 中打开一个熟悉的 Git 项目。按下 **⌘N**，从一个小任务开始，然后在**工作**界面跟进。

<details>
<summary>使用前需要了解的边界</summary>

- **Worktree 分离文件，不隔离权限。** 它不是安全沙箱，不会隔离凭据、进程或网络访问。合并变更时仍可能发生冲突。
- **宿主必须保持运行。** 只要宿主进程和机器仍在运行，托管会话就可以独立于应用窗口继续工作。重启机器会结束原进程；恢复会创建替代进程。
- **审阅仍然必要。** 接受工作前，请检查智能体权限、代码变更和验证结果。账号切换和远程会话行为受到提供商与运行时能力的限制。

[会话与恢复](https://docs.dureai.dev/cn/session-model) · [SSH](https://docs.dureai.dev/cn/remote-and-ssh) · [工作安全指南](https://docs.dureai.dev/cn/current-limits)

</details>

### 从源码搭建开发环境

在 Apple Silicon Mac 上安装 Git、Xcode Command Line Tools、[仓库指定的 Node 版本](../../.node-version)和 [rustup](https://rustup.rs/)，然后运行：

```sh
git clone https://github.com/hebbianai/dure.git
cd dure
corepack enable
pnpm install --frozen-lockfile
pnpm app:dev
```

这些命令会准备开发用运行时和 CLI，并启动应用。首次原生构建可能需要一些时间。想了解在你的操作系统上能构建和测试哪些部分，请先阅读[贡献指南](../../CONTRIBUTING.md#start-here)。本地 `.app` 安装、工具配置以及 Windows/Linux/iOS/Android 的步骤见[开发环境安装指南](../../CONTRIBUTING.md#development-installation)。

## 开源范围

Copyright (C) 2026 [Hebbian AI](../../NOTICE).

本仓库发布的桌面端、移动端、运行时（包括 Hmux）、CLI 和服务自有代码以 [Apache 许可证 2.0 版（Apache-2.0）](../../LICENSE)提供；第三方组件保留各自的许可证和声明。你可以按照这些许可证使用、修改和再分发代码。再分发时，必须按 Apache-2.0 的要求保留许可证、版权声明和 [NOTICE](../../NOTICE) 文件。此前以 MIT 或 GPL-3.0-only 发布的版本仍适用原有条款。

Dure 名称、标志、应用图标以及社区构建与 Hebbian AI 官方构建的区别见 [TRADEMARK.md](../../TRADEMARK.md)。

源代码许可不包含运营服务的访问权。签名密钥、部署凭据以及机密商业和运营记录保持非公开。

## 参与贡献

请阅读[贡献指南](../../CONTRIBUTING.md)和[行为准则](../../CODE_OF_CONDUCT.md)，或[报告问题、提出功能建议](https://github.com/hebbianai/dure/issues/new/choose)。安全漏洞请通过[安全政策](../../SECURITY.md)中的私密渠道报告。贡献与社区文档目前以英语提供。

- **发行说明:** [GitHub Releases](https://github.com/hebbianai/dure/releases)
- **隐私与使用数据:** [隐私与使用数据](https://docs.dureai.dev/cn/privacy-and-telemetry)
- **社区:** [Discord](https://discord.gg/aTuRV6DXhb)
- **动态:** [X · @hebbianai_](https://x.com/hebbianai_)

---

<div align="center">

**所有 AI 智能体，汇聚于一款应用。**

[下载 Dure](https://www.dureai.dev/download/mac/) · [阅读文档](https://docs.dureai.dev/cn/introduction) · [dureai.dev](https://www.dureai.dev/) · [X](https://x.com/hebbianai_) · [Discord](https://discord.gg/aTuRV6DXhb)

</div>
