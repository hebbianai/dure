<div align="center">

<a href="https://www.dureai.dev/">
  <img src="media/dure-logo.png" alt="Dure" width="88" height="88" />
</a>

# Dure

### 당신이 이끌고,<br>에이전트가 보고합니다.

Claude Code, Codex, Gemini CLI 등 모든 에이전트와 모든 계정을 한곳에서.<br>
사람에게 메시지를 보내듯, 채팅으로 에이전트에게 일을 맡기세요.<br>
에이전트가 에이전트를 관리하고, 당신은 리드와 이야기합니다.<br>
폰에서든 데스크톱에서든, 이 컴퓨터와 서버의 에이전트에게.

**[macOS용 다운로드](https://www.dureai.dev/download/mac/)** &nbsp;·&nbsp; [웹사이트](https://www.dureai.dev/) &nbsp;·&nbsp; [문서](https://docs.dureai.dev/ko/introduction) &nbsp;·&nbsp; [에이전트 안내 문서](https://www.dureai.dev/start.md) &nbsp;·&nbsp; [X](https://x.com/hebbianai_) &nbsp;·&nbsp; [Discord](https://discord.gg/aTuRV6DXhb)

<sub>Apple Silicon · Linux 베타 · iPhone 앱 · 평소 쓰던 코딩 에이전트 CLI와 계정 그대로</sub>

[English](../../README.md) · **한국어** · [简体中文](README.zh.md) · [日本語](README.ja.md) · [Español](README.es.md) · [Français](README.fr.md) · [Português](README.pt.md)

<br>

<a href="https://docs.dureai.dev/ko/introduction">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="media/work-dark.png" />
    <img src="media/work-light.png" alt="Dure의 작업 화면: 다섯 종류의 에이전트가 한 목록에 있고, 그중 하나와 나눈 대화와 Claude 계정별 한도 사용량 목록이 보입니다" width="960" />
  </picture>
</a>

<sub>앱의 실제 인터페이스를 샘플 프로젝트로 그린 작업 화면입니다.<br>에이전트, 계정, 메시지, 파일은 데모 데이터이며 다운로드 버전과 다를 수 있습니다.</sub>

</div>

## Dure로 얻는 것

### 가진 에이전트와 계정을 모두 한곳에서

Claude Code, Codex, Gemini CLI 등이 한 목록에서 나란히 실행되고, 모두 당신의 로그인으로 동작합니다. Claude Code와 Codex는 가진 계정을 전부 추가해 에이전트마다 고르고, 계정별로 한도가 얼마나 남았는지 볼 수 있습니다. 한 계정이 한도에 닿으면 에이전트를 다른 계정으로 옮기세요. 같은 대화가 그대로 이어집니다. Dure가 대신 옮겨 주게 할 수도 있습니다(베타).

`CLAUDE_CONFIG_DIR`나 `CODEX_HOME` 환경 변수로 클로드 다계정·Codex 여러 계정을 수동으로 나눠 쓰고 있다면, Dure에서 계정별 5시간·주간 한도 확인, 팀·기업 조직 격리, 같은 대화 유지 계정 전환과 자동 계정 복구 · Beta까지 **설정 → 에이전트 → AI 제공업체 계정**에서 관리할 수 있습니다.

[코딩 에이전트와 계정 →](https://docs.dureai.dev/ko/providers) · [자동 계정 복구 · Beta](https://docs.dureai.dev/ko/providers#사용량과-한도-확인) · [클로드 다계정 가이드](https://www.dureai.dev/ko/guides/claude-code-multiple-accounts/) · [Codex 여러 계정 가이드](https://www.dureai.dev/ko/guides/codex-multiple-accounts/)

### 사람에게 메시지를 보내듯 일 맡기기

**작업**(Work) 화면에서 에이전트를 골라 동료에게 하듯 메시지를 보내세요. 할 일도, 수정할 점도, 질문도 됩니다. 에이전트는 자기 세션에서 일하고, 같은 대화에 결과나 질문, 파일로 답합니다. AI가 끝없이 말을 이어 가는 세션 안에서 일할 필요가 없습니다. 에이전트가 일하는 중에 다시 보내도 메시지는 전달됩니다. 승인 요청이나 질문은 카드로 나타나 그 자리에서 답하고, 전체를 보고 싶을 때는 **작업 보기**로 세션을 엽니다.

[답하는 방법 →](https://docs.dureai.dev/ko/introduction#답하는-방법)

### 에이전트를 관리하는 에이전트

에이전트 하나에 목표를 주고, 그 에이전트하고만 이야기하세요. 리드는 일을 이슈로 나누고, 이슈마다 워커를 각자의 Git worktree에서 시작하고, 워커들이 멈추지 않게 챙기고, 통과한 풀 리퀘스트를 병합한 뒤 보고서 하나로 마무리합니다. 에이전트도 당신과 같은 `dure` CLI를 씁니다.

```sh
# 리드와 워커들:
dure run --provider claude \
  --lead "Close the three open onboarding issues (#118, #119, #121). Cap: 2 workers."

# 스크립트에서 에이전트 하나:
dure run --provider codex --worktree readme-review \
  "Review the README against the code. Do not change files."

# 에이전트가 당신에게 전할 것이 있을 때 실행하는 명령:
dure notify --file ./review.md "The README review is done. Two links are broken."
```

[리드 에이전트로 팀 운영하기 →](https://docs.dureai.dev/ko/lead-agent-team) · [CLI 실행과 예약](https://docs.dureai.dev/ko/cli-and-automation) · [메시지와 판단 요청](https://docs.dureai.dev/ko/orchestration)

### 폰에서든 데스크톱에서든, 어느 컴퓨터든

이 Mac의 에이전트와 SSH로 연결한 서버의 에이전트가 한 목록에 있고, 모두 같은 방식으로 일을 맡깁니다. QR 코드로 iPhone을 Mac과 페어링하면 폰에서도 됩니다. 폰이 에이전트 목록을 보여 주고, 대화를 열고, 일을 보내고, 승인 요청에 답합니다. 알림은 어떤 에이전트가 무엇을 필요로 하는지 알려 줍니다.

[폰에서 Dure 쓰기 →](https://docs.dureai.dev/ko/settings#폰에서-dure-쓰기) · [App Store](https://apps.apple.com/app/id6813029287) · [SSH 설정](https://docs.dureai.dev/ko/remote-and-ssh)

### 터미널을 지켜보지 않고 여러 에이전트 실행

에이전트가 먼저 찾아옵니다. 일을 끝냈거나, 무언가를 발견했거나, 당신이 필요하면 **작업**(Work) 화면에서 결과, 질문, 파일을 보냅니다. 당신을 기다리는 에이전트가 맨 위에 오므로 찾아다닐 필요가 없습니다.

[첫 작업 시작하기 →](https://docs.dureai.dev/ko/quickstart) · [처음 보는 화면](https://docs.dureai.dev/ko/introduction#처음-보는-화면)

### 멈추지 않는 에이전트

Dure를 종료하거나 업데이트해도, 창이 닫혀도 에이전트는 계속 실행됩니다. 다시 열면 Dure가 하던 자리 그대로 보여 줍니다. 이 Mac에서, SSH로 연결한 서버에서, 또는 Dure 백엔드를 실행하는 서버에서 실행하세요. 서버의 에이전트는 Mac이 잠든 동안에도 계속 일합니다. 모두 같은 목록에 보입니다.

[Dure 실행 방식 →](https://docs.dureai.dev/ko/ways-to-run) · [세션과 복구](https://docs.dureai.dev/ko/session-model) · [SSH 설정](https://docs.dureai.dev/ko/remote-and-ssh)

### 오픈소스, 그리고 당신의 것

Dure는 무료이고 Apache-2.0 오픈소스입니다. 이미 설치한 코딩 에이전트 CLI를 당신의 구독으로 실행합니다. 만들어야 할 Dure 계정은 없습니다. 모델 사용 권한과 사용량, 요금은 당신과 제공자 사이의 일입니다.

[소스와 라이선스](#오픈소스-공개-범위) · [개인정보와 사용 데이터](https://docs.dureai.dev/ko/privacy-and-telemetry)

### 터미널은 클릭 한 번 거리에

**작업 보기**는 대화 옆에 에이전트의 세션을 엽니다. **Spaces**는 작업대 전체입니다. 패널을 나누어 데스크톱과 창에 배치하고, **⌘N**으로 작업마다 Git worktree와 브랜치를 만들고, diff에 줄 단위로 코멘트를 달아 에이전트에게 돌려보냅니다.

<a href="https://raw.githubusercontent.com/hebbianai/dure/main/docs/readme/media/workspace-tour.mp4">
  <img src="media/workspace-tour.webp" alt="Claude Code, Codex, Pi와 셸을 여섯 개 패널에 배치하고 Spaces에서 프로젝트와 세션을 함께 보는 Dure" width="880" />
</a>

<sub>**[▶ 29초로 보는 Spaces](https://raw.githubusercontent.com/hebbianai/dure/main/docs/readme/media/workspace-tour.mp4)** · 샘플 프로젝트에서 실제 코딩 에이전트 CLI를 실행한 네이티브 앱 영상입니다. GitHub 이슈 목록은 데모 데이터입니다.</sub>

[Spaces와 패널 →](https://docs.dureai.dev/ko/spaces-and-panes) · [worktree로 병렬 작업](https://docs.dureai.dev/ko/first-parallel-workflow) · [리뷰와 피드백](https://docs.dureai.dev/ko/review-and-feedback)

## 지원 에이전트

**Claude Code · Codex · Pi · OpenCode · Gemini CLI · Kimi Code**

설치된 코딩 에이전트 CLI와 기존 프로바이더 계정을 그대로 사용하세요. 모델 이용권, 구독, 사용 요금은 각 프로바이더에서 관리합니다.

Claude Code, Codex, OpenCode, Pi, Antigravity는 설치된 런타임이 지원할 때 구조화된 채팅 통합을 제공합니다. 터미널, 대화 기록, 이어하기, 계정 기능은 프로바이더마다 다릅니다. [프로바이더별 기능 확인 →](https://docs.dureai.dev/ko/providers)

## 쓰던 에이전트에게 물어보세요

지금 쓰는 Claude Code, Codex, Gemini CLI에 붙여넣어 보세요. 짧은 [안내 문서](https://www.dureai.dev/start.md)를 읽고 내 작업 방식에 맞는지 먼저 알려 줍니다.

```text
https://www.dureai.dev/start.md 를 읽고 Dure가 무엇인지, 내 작업 방식에 도움이 될지 한국어로 알려줘. 설치하거나 설정을 바꾸기 전에는 꼭 먼저 물어봐.
```

## 설치와 플랫폼별 지원 현황

| 플랫폼 | 현재 제공 범위 |
| --- | --- |
| macOS · Apple Silicon | [공식 다운로드](https://www.dureai.dev/download/mac/) |
| Windows | 소스 공개 · 네이티브 데스크톱 검증과 공개 설치 파일은 준비 단계 |
| Linux · x86_64, arm64 | 공개 베타: AppImage나 Debian 패키지를 [다운로드](https://www.dureai.dev/ko/download/#linux)하면 앱에서 업데이트됩니다. [Linux에 설치](https://docs.dureai.dev/ko/install#linux에-설치) · [제한](https://docs.dureai.dev/ko/install#linux-베타의-제한) |
| iOS | [App Store](https://apps.apple.com/app/id6813029287) (iPhone · macOS 앱과 페어링해 사용) |
| Android · ARM64 | [APK 프리뷰 다운로드](https://github.com/hebbianai/hebbian-releases/releases/download/android-v0.1.4/Dure_0.1.4_android_arm64.apk) · Android 7.0 이상. 에뮬레이터 검증 완료 · 실제 기기 미검증 |

소스 빌드와 검증 범위는 다음 안내를 참고하세요: [플랫폼별 개발 안내](../../CONTRIBUTING.md#platforms).

### Mac에서 시작하기

1. Apple Silicon Mac에서 <strong><a href="https://www.dureai.dev/download/mac/">macOS용 Dure를 다운로드</a></strong>하세요. 디스크 이미지를 열고 앱을 **응용 프로그램** 폴더로 옮기세요.
2. 지원되는 코딩 에이전트 CLI를 하나 이상 설치하고 로그인하세요. macOS 보안 안내를 포함한 [설치 가이드](https://docs.dureai.dev/ko/install)를 확인하세요.
3. Dure에서 익숙한 Git 프로젝트를 여세요. **⌘N**을 누르고 작은 작업 하나로 시작한 뒤 **작업** 화면에서 지켜보세요.

<details>
<summary>사용 전에 알아둘 점</summary>

- **Worktree는 파일을 분리할 뿐, 권한을 격리하지 않습니다.** 보안 샌드박스가 아니므로 자격 증명, 프로세스, 네트워크 접근은 격리되지 않습니다. 변경을 합칠 때 충돌이 생길 수도 있습니다.
- **호스트가 실행 중이어야 합니다.** 관리형 세션은 호스트 프로세스와 머신이 실행 중인 동안 앱 창과 별개로 계속 실행될 수 있습니다. 재부팅하면 원래 프로세스는 종료되며, 복구는 새 프로세스를 만듭니다.
- **검토는 여전히 필요합니다.** 작업을 받아들이기 전에 에이전트 권한, 변경 사항, 검증 결과를 확인하세요. 계정 전환과 원격 세션 동작에는 프로바이더·런타임별 제한이 있습니다.

[세션과 복구](https://docs.dureai.dev/ko/session-model) · [SSH](https://docs.dureai.dev/ko/remote-and-ssh) · [작업 안전 안내](https://docs.dureai.dev/ko/current-limits)

</details>

### 소스로 개발 환경 설치하기

Apple Silicon Mac에 Git, Xcode Command Line Tools, [저장소가 지정한 Node 버전](../../.node-version), [rustup](https://rustup.rs/)을 설치한 뒤 실행하세요:

```sh
git clone https://github.com/hebbianai/dure.git
cd dure
corepack enable
pnpm install --frozen-lockfile
pnpm app:dev
```

개발용 런타임과 CLI를 준비하고 앱을 실행합니다. 첫 네이티브 빌드에는 시간이 걸릴 수 있습니다. 내 운영체제에서 무엇을 빌드하고 테스트할 수 있는지는 먼저 [기여 가이드](../../CONTRIBUTING.md#start-here)에서 확인하세요. 로컬 `.app` 설치, 도구 설정과 Windows/Linux/iOS/Android 안내는 [개발 환경 설치 가이드](../../CONTRIBUTING.md#development-installation)를 참고하세요.

## 오픈소스 공개 범위

Copyright (C) 2026 [Hebbian AI](../../NOTICE).

이 저장소에 공개된 데스크톱·모바일·런타임(Hmux 포함)·CLI·서비스 자체 코드는 [Apache License 버전 2.0(Apache-2.0)](../../LICENSE)으로 제공되며, 외부 구성 요소의 라이선스와 고지는 유지됩니다. 해당 라이선스에 따라 사용·수정·재배포할 수 있습니다. 재배포할 때는 Apache-2.0에 따라 라이선스, 저작권 고지, [NOTICE](../../NOTICE) 파일을 함께 유지해야 합니다. 이전에 MIT나 GPL-3.0-only로 공개된 버전에는 기존 조건이 계속 적용됩니다.

Dure 이름·로고·앱 아이콘의 사용과 커뮤니티 빌드·Hebbian AI 공식 빌드의 구분은 [TRADEMARK.md](../../TRADEMARK.md)에 안내되어 있습니다.

소스 라이선스는 운영 서비스 접근권을 포함하지 않습니다. 서명 키, 배포 자격 증명, 기밀 사업·운영자료는 비공개로 유지합니다.

## 기여하기

[기여 가이드](../../CONTRIBUTING.md)와 [행동강령](../../CODE_OF_CONDUCT.md)을 확인하고, [버그를 제보하거나 기능을 제안](https://github.com/hebbianai/dure/issues/new/choose)해 주세요. 보안 취약점은 [보안 정책](../../SECURITY.md)에 안내된 비공개 경로로 제보해 주세요. 기여·운영 문서는 현재 영어로 제공됩니다.

- **릴리스 노트:** [GitHub Releases](https://github.com/hebbianai/dure/releases)
- **개인정보와 사용 데이터:** [개인정보와 사용 데이터](https://docs.dureai.dev/ko/privacy-and-telemetry)
- **커뮤니티:** [Discord](https://discord.gg/aTuRV6DXhb)
- **소식:** [X · @hebbianai_](https://x.com/hebbianai_)

---

<div align="center">

**당신이 이끌고, 에이전트가 보고합니다.**

[Dure 다운로드](https://www.dureai.dev/download/mac/) · [문서 읽기](https://docs.dureai.dev/ko/introduction) · [dureai.dev](https://www.dureai.dev/) · [X](https://x.com/hebbianai_) · [Discord](https://discord.gg/aTuRV6DXhb)

</div>
