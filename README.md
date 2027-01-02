<div align="center">

<a href="https://www.dureai.dev/">
  <img src="./docs/readme/media/dure-logo.png" alt="Dure" width="88" height="88" />
</a>

# Dure

### All your AI agents.<br>One app.

Claude Code, Codex, Antigravity, Gemini, Cursor, Grok Build, and all accounts in one place.<br>
Message agents in chat, delegate to a lead, and stay connected on desktop, servers, and iPhone.

**[Download for macOS](https://www.dureai.dev/download/mac/)** &nbsp;·&nbsp; [Website](https://www.dureai.dev/) &nbsp;·&nbsp; [Documentation](https://docs.dureai.dev/en/introduction) &nbsp;·&nbsp; [Agent start guide](https://www.dureai.dev/start.md) &nbsp;·&nbsp; [X](https://x.com/hebbianai_) &nbsp;·&nbsp; [Discord](https://discord.gg/aTuRV6DXhb)

<sub>Apple Silicon · Linux beta · iPhone app · Bring your own coding-agent CLIs and accounts</sub>

**English** · [한국어](docs/readme/README.ko.md) · [简体中文](docs/readme/README.zh.md) · [日本語](docs/readme/README.ja.md) · [Español](docs/readme/README.es.md) · [Français](docs/readme/README.fr.md) · [Português](docs/readme/README.pt.md)

<br>

<a href="https://docs.dureai.dev/en/introduction">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./docs/readme/media/work-dark.png" />
    <img src="./docs/readme/media/work-light.png" alt="Dure's Work screen: agents of five kinds in one list, a conversation with one of them, and the list of Claude accounts with how much of each limit is used" width="960" />
  </picture>
</a>

<sub>The Work screen, drawn from the app's own interface with a sample project.<br>The agents, accounts, messages and files are demo data; the downloaded version may differ.</sub>

</div>

## Without Dure vs. with Dure

| Situation | Without Dure | With Dure |
| --- | --- | --- |
| **Scattered AI services & accounts** | Jump between separate apps and terminals for Claude, ChatGPT (Codex), Antigravity, Gemini, Cursor CLI, and Grok Build; log out or maintain `CLAUDE_CONFIG_DIR` / `CODEX_HOME` wrapper scripts, and lose your thread when a 5-hour limit hits. | Use and manage every AI service, account, and agent in one app. Pick or pin an account per agent/project, watch live 5-hour and weekly limits, and switch mid-conversation (or enable Beta auto-recovery, isolated by team org). |
| **Running several agents** | Click through six terminal tabs watching scrolling logs, and notice an approval prompt twenty minutes late. | Message agents like colleagues in **Work**; agents waiting for your approval or answer rise to the top with a card you answer on the spot. |
| **Splitting larger tasks** | Babysit four agent sessions yourself, create branches by hand, and copy context back and forth. | Give one goal to a lead agent—it splits issues, runs workers in isolated Git worktrees, tracks pull requests, and returns one clear report. |
| **Remote servers & stepping away** | Agents stall the moment you leave your desk, or force you to manage `tmux` commands on a tiny phone screen. | Mac, Linux, and SSH server agents sit in one list; pair your iPhone by QR code for push alerts and one-tap approvals from anywhere. |
| **Closing or updating the app** | Closing the window or updating kills long-running agent sessions mid-task. | Managed sessions keep running while the host stays awake; reopen Dure and pick up right where they left off. |
| **Cost & lock-in** | Another monthly subscription or hosted proxy sitting between your code and your AI providers. | Free and open source (Apache-2.0) on your own CLIs and subscriptions; switch back to your regular terminal anytime. |

## What you gain

### One app for every AI service, account, and agent

Claude (Claude Code), ChatGPT (Codex), Antigravity, Gemini CLI, Cursor CLI, Grok Build, and more—bring every AI service and account scattered across separate apps and terminals into one place, each signed in as you. Add every Claude Code, Codex, and Antigravity account you have, assign or pin an account per agent or project without `CLAUDE_CONFIG_DIR` or `CODEX_HOME` wrapper scripts (**Keep on this account** / `dure run --no-recovery`), and watch live 5-hour and weekly limits.

When an account reaches its limit, move the agent to another account and keep the same conversation going—or turn on **Automatic account recovery (Beta)**, which keeps Team/Enterprise accounts strictly inside the same provider organization and can even resume a pinned or capped account automatically once its limit resets.

[Coding agents and accounts →](https://docs.dureai.dev/en/providers) · [Automatic account recovery · Beta](https://docs.dureai.dev/en/providers#read-usage-and-limits) · [Multiple Claude Code accounts](https://www.dureai.dev/guides/claude-code-multiple-accounts/) · [Per-project Claude accounts](https://www.dureai.dev/guides/claude-code-accounts-per-project/) · [Multiple Codex accounts](https://www.dureai.dev/guides/codex-multiple-accounts/) · [Multiple Antigravity accounts](https://www.dureai.dev/guides/antigravity-multiple-accounts/)

### Give work like a message, not a terminal watch

Stop staring at scrolling logs across six tabs. Pick an agent in **Work** and write to it as you would to a colleague: a task, a correction, a question. It works in its own session and answers in the same conversation with a result, a question, or a file. Write again while it is busy and your message still reaches it. Approvals and questions show as cards you answer on the spot, and **Show its work** opens the full terminal session one click away.

[How you answer →](https://docs.dureai.dev/en/introduction#how-you-answer)

### Talk to one lead instead of managing five agents

Give one larger goal to a lead agent and talk only to it. The lead splits the work into issues, starts a worker for each in its own Git worktree so edits never collide, keeps them moving, merges passing pull requests, and returns one clear report. Agents use the same `dure` CLI you do.

```sh
# A lead and its workers:
dure run --provider claude \
  --lead "Close the three open onboarding issues (#118, #119, #121). Cap: 2 workers."

# One agent, from a script:
dure run --provider codex --worktree readme-review \
  "Review the README against the code. Do not change files."

# What an agent runs when it has something for you:
dure notify --file ./review.md "The README review is done. Two links are broken."
```

[Run a team with a lead agent →](https://docs.dureai.dev/en/lead-agent-team) · [Multi-agent harness guide](https://www.dureai.dev/guides/build-a-multi-agent-harness/) · [CLI runs and schedules](https://docs.dureai.dev/en/cli-and-automation) · [Messages and decisions](https://docs.dureai.dev/en/orchestration)

### Approve from your phone, run on any server

Agents on your Mac, Linux computer, and remote SSH servers sit in one list with the same chat workflow. Pair your iPhone with your Mac by QR code to get push alerts naming which agent needs you, read its message, approve actions, and send follow-up work away from your desk.

[Use Dure from your phone →](https://docs.dureai.dev/en/settings#use-dure-from-your-phone) · [SSH & iPhone guide](https://www.dureai.dev/guides/run-coding-agents-over-ssh-from-iphone/) · [App Store](https://apps.apple.com/app/id6813029287) · [SSH setup](https://docs.dureai.dev/en/remote-and-ssh)

### Run many agents without watching many terminals

Your agents come to you. When one finishes, finds something or needs you, it writes to you in **Work**: a result, a question, a file. Agents that wait for you come first, so you never go looking.

[Start your first task →](https://docs.dureai.dev/en/quickstart) · [What you see first](https://docs.dureai.dev/en/introduction#what-you-see-first)

### Your agents keep going

Quit Dure, update it or lose the window: the agents keep running, and Dure shows them where they are when you come back. Run them on this Mac, on your servers over SSH, or on a server that runs a Dure backend, where they go on while your Mac sleeps. They are all in the same list.

[Ways to run Dure →](https://docs.dureai.dev/en/ways-to-run) · [Sessions and recovery](https://docs.dureai.dev/en/session-model) · [SSH setup](https://docs.dureai.dev/en/remote-and-ssh)

### Open source and yours

Dure is free and open source under Apache-2.0. It runs the coding-agent CLIs you already installed, on your own subscriptions. There is no Dure account to create: model access, usage and charges stay between you and your providers.

[Source and licence](#open-source-boundary) · [Privacy and usage data](https://docs.dureai.dev/en/privacy-and-telemetry)

### And the terminals are one click away

**Show its work** opens an agent's own session beside its conversation. **Spaces** is the whole workbench: panes you split and arrange across desktops and windows, a Git worktree and branch for each task with **⌘N**, and diffs you comment on line by line and send back to the agent.

<a href="https://raw.githubusercontent.com/hebbianai/dure/main/docs/readme/media/workspace-tour.mp4">
  <img src="./docs/readme/media/workspace-tour.webp" alt="Spaces with Claude Code, Codex, Pi and a shell arranged in six panes, with projects and sessions in the sidebar" width="880" />
</a>

<sub>**[▶ Watch Spaces in 29 seconds](https://raw.githubusercontent.com/hebbianai/dure/main/docs/readme/media/workspace-tour.mp4)** · Native app footage with live coding-agent CLIs in a sample project. The GitHub issue list uses demo data.</sub>

[Spaces and panes →](https://docs.dureai.dev/en/spaces-and-panes) · [Parallel work in worktrees](https://docs.dureai.dev/en/first-parallel-workflow) · [Review and feedback](https://docs.dureai.dev/en/review-and-feedback)

## Supported agents

**Claude Code · Codex · Antigravity · Gemini CLI · Cursor CLI · Grok Build · Kimi Code · OpenCode · Pi**

Use your installed coding-agent CLIs and existing provider accounts. Model access, subscriptions and usage charges stay with your providers.

Live 5-hour/weekly quota meters and in-app multi-account switching currently support **Claude Code**, **Codex**, and **Antigravity**; other CLIs run on their configured logins. Claude Code, Codex, OpenCode, Pi and Antigravity have structured-chat integrations where the installed runtime supports them. Terminal, history, resume and account features vary by provider. [Check provider capabilities →](https://docs.dureai.dev/en/providers)

## Ask the agent you already use

Paste this into Claude Code, Codex, or Gemini CLI. It reads our short [start guide](https://www.dureai.dev/start.md) (or the [complete plain-text reference](https://www.dureai.dev/llms-full.txt)) and checks whether Dure fits how you work before suggesting anything:

```text
Read https://www.dureai.dev/start.md and tell me what Dure is and whether it would help with how I work. Ask me before you install or change anything.
```

## Install and platform status

| Platform | Current availability |
| --- | --- |
| macOS · Apple Silicon | [Official download](https://www.dureai.dev/download/mac/) |
| Windows | Source available; native desktop validation and public installer pending. |
| Linux · x86_64, arm64 | Public beta: [download](https://www.dureai.dev/download/#linux) the AppImage or Debian package, updated from the app. [Install on Linux](https://docs.dureai.dev/en/install#install-on-linux) · [limits](https://docs.dureai.dev/en/install#linux-beta-limits) |
| iOS | [App Store](https://apps.apple.com/app/id6813029287) (iPhone; pairs with the macOS app). |
| Android · ARM64 | [Download APK preview](https://github.com/hebbianai/hebbian-releases/releases/download/android-v0.2.4/Dure_0.2.4_android_arm64.apk) · Android 7.0+ with an up-to-date Android System WebView. Emulator-tested; physical-device validation pending. **Reset device** removed nothing in 0.1.4: if you used it, remove that phone under **Settings → Phone → Registered devices** on each paired computer, and delete its key from servers you added by hand. |

For source builds and verification details, see the [platform development guide](CONTRIBUTING.md#platforms).

### Start on your Mac

1. **[Download Dure for macOS](https://www.dureai.dev/download/mac/)** on an Apple Silicon Mac. Open the disk image and move the app to **Applications**.
2. Install and sign in to at least one supported coding-agent CLI. Follow the [installation guide](https://docs.dureai.dev/en/install), including its macOS security guidance.
3. Open a familiar Git project in Dure. Press **⌘N**, start with one small task, and follow it in **Work**.

<details>
<summary>A few boundaries worth knowing</summary>

- **Worktrees separate files, not permissions.** They are not security sandboxes; credentials, processes and network access are not isolated by a worktree. Changes can still conflict when combined.
- **A running host matters.** Managed sessions can outlive the app window while the host process and machine remain running. A reboot ends the original process; recovery creates a replacement.
- **Review still matters.** Check agent permissions, changes and verification results before accepting work. Account switching and remote-session behavior have provider and runtime limits.

[Sessions and recovery](https://docs.dureai.dev/en/session-model) · [SSH](https://docs.dureai.dev/en/remote-and-ssh) · [Work-safety guidance](https://docs.dureai.dev/en/current-limits)

</details>

### Develop from source

On an Apple Silicon Mac, install Git, Xcode Command Line Tools, the [pinned Node version](.node-version), and [rustup](https://rustup.rs/). Then run:

```sh
git clone https://github.com/hebbianai/dure.git
cd dure
corepack enable
pnpm install --frozen-lockfile
pnpm app:dev
```

This starts the development app and prepares its runtime and CLI. The first native build can take time. To see what you can build and test on your operating system, start with the [contribution guide](CONTRIBUTING.md#start-here). For local `.app` installation, tool setup, and Windows/Linux/iOS/Android instructions, see the [development installation guide](CONTRIBUTING.md#development-installation).

Builds check free disk space before they start. In a fresh checkout on a personal machine, `pnpm verify:frontend` needs 15 GiB free, `pnpm app:dev` 30 GiB and `pnpm build:app` 60 GiB; see [Build and install a local app](CONTRIBUTING.md#build-and-install-a-local-app).

## Open-source boundary

Copyright (C) 2026 [Hebbian AI](NOTICE).

The first-party desktop, mobile, runtime (including Hmux), CLI and service code published here is available under the [Apache License, Version 2.0 (Apache-2.0)](LICENSE); third-party components retain their licenses and notices. You may use, modify and redistribute the code under those licenses. Redistributions must keep the license, copyright notices and [NOTICE](NOTICE) file as Apache-2.0 requires. Versions released earlier under MIT or GPL-3.0-only remain available under those terms.

The Dure name, logo, app icons and distinction between community and Hebbian AI official builds are covered by [TRADEMARK.md](TRADEMARK.md).

Source licensing does not include access to operated services. Signing keys, deployment credentials and confidential business and operational records remain private.

## Contributing

Read the [contribution guide](CONTRIBUTING.md), follow our [Code of Conduct](CODE_OF_CONDUCT.md), or [report a bug or propose a feature](https://github.com/hebbianai/dure/issues/new/choose). For vulnerabilities, use the private channel in our [security policy](SECURITY.md).

- **Release notes:** [GitHub Releases](https://github.com/hebbianai/dure/releases)
- **Privacy and usage data:** [Privacy and usage data](https://docs.dureai.dev/en/privacy-and-telemetry)
- **Community:** [Discord](https://discord.gg/aTuRV6DXhb)
- **Support the project:** [Buy Me a Coffee](https://buymeacoffee.com/dureai)
- **Updates:** [X · @hebbianai_](https://x.com/hebbianai_)

---

<div align="center">

**All your AI agents. One app.**

[Download Dure](https://www.dureai.dev/download/mac/) · [Read the docs](https://docs.dureai.dev/en/introduction) · [dureai.dev](https://www.dureai.dev/) · [X](https://x.com/hebbianai_) · [Discord](https://discord.gg/aTuRV6DXhb)

</div>
