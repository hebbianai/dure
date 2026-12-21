<div align="center">

<a href="https://www.dureai.dev/">
  <img src="./docs/readme/media/dure-logo.png" alt="Dure" width="88" height="88" />
</a>

# Dure

### You lead.<br>Your agents report back.

Claude Code, Codex, Gemini CLI and more, with all your accounts, in one place.<br>
Run as many as you like. They come to you, on your Mac and your iPhone.

**[Download for macOS](https://www.dureai.dev/download/mac/)** &nbsp;·&nbsp; [Website](https://www.dureai.dev/) &nbsp;·&nbsp; [Documentation](https://docs.dureai.dev/en/introduction) &nbsp;·&nbsp; [X](https://x.com/hebbianai_) &nbsp;·&nbsp; [Discord](https://discord.gg/aTuRV6DXhb)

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

## What you gain

### Every agent and every account you have, in one place

Claude Code, Codex, Gemini CLI and others run side by side in one list, each signed in as you. Add every Claude Code and Codex account you have, pick one for each agent, and see how much of each limit is left. When an account reaches its limit, move the agent to another one and the same conversation goes on. Dure can make that move for you (Beta).

[Coding agents and accounts →](https://docs.dureai.dev/en/providers) · [Automatic account recovery](https://docs.dureai.dev/en/providers#read-usage-and-limits)

### Run many agents without watching many terminals

Your agents come to you. When one finishes, finds something or needs you, it writes to you in **Work**: a result, a question, a file. You answer in the same conversation, even while it is busy. Agents that wait for you come first, so you never go looking.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="./docs/readme/media/work-conversation-dark.png" />
  <img src="./docs/readme/media/work-conversation-light.png" alt="A Work conversation: an agent reports a nightly import with a result table and an attached report, the person answers, and the agent says what it did next" width="880" />
</picture>

[Start your first task →](https://docs.dureai.dev/en/quickstart) · [What you see first](https://docs.dureai.dev/en/introduction#what-you-see-first)

### Your agents keep going

Quit Dure, update it or lose the window: the agents keep running, and Dure shows them where they are when you come back. Run them on this Mac, on your servers over SSH, or on a server that runs a Dure backend, where they go on while your Mac sleeps. They are all in the same list.

[Ways to run Dure →](https://docs.dureai.dev/en/ways-to-run) · [Sessions and recovery](https://docs.dureai.dev/en/session-model) · [SSH setup](https://docs.dureai.dev/en/remote-and-ssh)

### Answer from anywhere

Pair your iPhone with your Mac by QR code. The alert names the agent and says what it needs. Approve once or always allow, reply in the agent's session, and the work moves on while you are away from your desk.

[Use Dure from your phone →](https://docs.dureai.dev/en/settings#use-dure-from-your-phone) · [App Store](https://apps.apple.com/app/id6813029287)

### Agents that lead agents

Give one agent a goal. It splits the work into issues, starts a worker for each in its own Git worktree, merges the pull requests that pass and ends with one report. Agents use the same `dure` CLI you do.

```sh
# A lead and its workers:
dure run --provider claude \
  --lead "Close the three open onboarding issues (#118, #119, #121). Cap: 2 workers."

# One agent, from a script:
dure run --provider codex --worktree readme-review \
  "Review the README against the code. Do not change files."

# What an agent runs when it has something for you:
dure notify "The README review is done. Two links are broken." --file ./review.md
```

[Run a team with a lead agent →](https://docs.dureai.dev/en/lead-agent-team) · [CLI runs and schedules](https://docs.dureai.dev/en/cli-and-automation) · [Messages and decisions](https://docs.dureai.dev/en/orchestration)

### Open source and yours

Dure is free and open source under Apache-2.0. It runs the coding-agent CLIs you already installed, on your own subscriptions. There is no Dure account to create: model access, usage and charges stay between you and your providers.

[Source and licence](#open-source-boundary) · [Privacy and telemetry](https://docs.dureai.dev/en/privacy-and-telemetry)

### And the terminals are one click away

**Show its work** opens an agent's own session beside its conversation. **Spaces** is the whole workbench: panes you split and arrange across desktops and windows, a Git worktree and branch for each task with **⌘N**, and diffs you comment on line by line and send back to the agent.

<a href="https://raw.githubusercontent.com/hebbianai/dure/main/docs/readme/media/workspace-tour.mp4">
  <img src="./docs/readme/media/workspace-tour.webp" alt="Spaces with Claude Code, Codex, Pi and a shell arranged in six panes, with projects and sessions in the sidebar" width="880" />
</a>

<sub>**[▶ Watch Spaces in 29 seconds](https://raw.githubusercontent.com/hebbianai/dure/main/docs/readme/media/workspace-tour.mp4)** · Native app footage with live coding-agent CLIs in a sample project. The GitHub issue list uses demo data.</sub>

[Spaces and panes →](https://docs.dureai.dev/en/spaces-and-panes) · [Parallel work in worktrees](https://docs.dureai.dev/en/first-parallel-workflow) · [Review and feedback](https://docs.dureai.dev/en/review-and-feedback)

## Supported agents

**Claude Code · Codex · Pi · OpenCode · Gemini CLI · Kimi Code**

Use your installed coding-agent CLIs and existing provider accounts. Model access, subscriptions and usage charges stay with your providers.

Claude Code, Codex, OpenCode and Pi have structured-chat integrations where the installed runtime supports them. Terminal, history, resume and account features vary by provider. [Check provider capabilities →](https://docs.dureai.dev/en/providers)

## Install and platform status

| Platform | Current availability |
| --- | --- |
| macOS · Apple Silicon | [Official download](https://www.dureai.dev/download/mac/) |
| Windows | Source available; native desktop validation and public installer pending. |
| Linux · x86_64, arm64 | Public beta: [download](https://www.dureai.dev/download/#linux) the AppImage or Debian package, updated from the app. [Install on Linux](https://docs.dureai.dev/en/install#install-on-linux) · [limits](https://docs.dureai.dev/en/install#linux-beta-limits) |
| iOS | [App Store](https://apps.apple.com/app/id6813029287) (iPhone; pairs with the macOS app). |
| Android · ARM64 | [Download APK preview](https://github.com/hebbianai/hebbian-releases/releases/download/android-v0.1.4/Dure_0.1.4_android_arm64.apk) · Android 7.0+. Emulator-tested; physical-device validation pending. |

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
- **Privacy and telemetry:** [Privacy and telemetry](https://docs.dureai.dev/en/privacy-and-telemetry)
- **Community:** [Discord](https://discord.gg/aTuRV6DXhb)
- **Support the project:** [Buy Me a Coffee](https://buymeacoffee.com/dureai)
- **Updates:** [X · @hebbianai_](https://x.com/hebbianai_)

---

<div align="center">

**You lead. Your agents report back.**

[Download Dure](https://www.dureai.dev/download/mac/) · [Read the docs](https://docs.dureai.dev/en/introduction) · [dureai.dev](https://www.dureai.dev/) · [X](https://x.com/hebbianai_) · [Discord](https://discord.gg/aTuRV6DXhb)

</div>
