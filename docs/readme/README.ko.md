<div align="center">

<a href="https://www.dureai.dev/">
  <img src="media/dure-logo.png" alt="Dure" width="88" height="88" />
</a>

# Dure

### 모든 AI 에이전트를<br>하나의 앱에.

클로드·챗지피티(Codex)·안티그래비티·제미나이·커서·그록 빌드와 여러 계정을 한곳에서.<br>
채팅으로 일을 맡기고, 리드가 작업을 챙기며, PC·서버·iPhone 어디서든 이어 갑니다.

**[macOS용 다운로드](https://www.dureai.dev/download/mac/)** &nbsp;·&nbsp; [웹사이트](https://www.dureai.dev/ko/) &nbsp;·&nbsp; [문서](https://docs.dureai.dev/ko/introduction) &nbsp;·&nbsp; [에이전트 안내 문서](https://www.dureai.dev/start.md) &nbsp;·&nbsp; [X](https://x.com/hebbianai_) &nbsp;·&nbsp; [Discord](https://discord.gg/aTuRV6DXhb)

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

## 기존 방식 vs. Dure를 쓰면

| 상황 | 기존 방식 | Dure를 쓰면 |
| --- | --- | --- |
| **흩어진 AI 서비스·계정·에이전트** | 클로드·챗지피티(Codex)·안티그래비티·제미나이·커서·그록 빌드를 앱과 터미널마다 따로 켜고, 계정을 바꿀 때마다 로그아웃하거나 `CLAUDE_CONFIG_DIR`·`CODEX_HOME` 래퍼 스크립트를 관리해야 합니다. 5시간 한도에 걸리면 대화도 끊깁니다. | 여러 군데 퍼져 있는 AI 서비스·계정·에이전트를 하나의 앱에서 쓰고 관리합니다. 에이전트·프로젝트마다 계정을 지정·고정하고, 계정별 5시간·주간 남은 한도를 보며 대화 도중 끊김 없이 전환합니다(Beta 자동 복구·팀 조직 분리). |
| **에이전트 여러 개 동시 실행** | 터미널 탭 6개를 오가며 로그를 지켜보다가, 승인 대기에 걸려 멈춘 에이전트를 한참 뒤에 발견합니다. | **Work**에서 동료에게 말하듯 채팅으로 일을 맡기고, 승인이나 답이 필요한 에이전트만 맨 위로 올라와 바로 응답합니다. |
| **큰 작업 나눠서 진행** | 에이전트 4개를 사람이 일일이 붙잡고 지시하며, 브랜치 생성과 결과 정리를 직접 챙깁니다. | 리드 에이전트 1명과만 대화하면, 리드가 일을 나누고 작업자를 각자의 Git worktree에서 돌려 PR과 보고서로 모아 옵니다. |
| **원격 서버와 자리 비움** | 자리를 비우면 승인 대기에서 작업이 멈추고, 서버 작업은 작은 폰 화면에서 SSH·`tmux` 명령으로 확인해야 합니다. | Mac·Linux·SSH 서버 에이전트가 한 목록에 모이고, QR 코드로 연결한 iPhone 알림으로 밖에서도 바로 확인·승인합니다. |
| **앱 종료와 업데이트** | 창을 닫거나 앱을 업데이트하면 한창 돌던 에이전트 세션이 끊어져 다시 시작해야 합니다. | 앱을 닫거나 업데이트해도 호스트가 켜져 있으면 에이전트가 계속 일하고, 다시 열면 하던 자리 그대로 이어집니다. |
| **비용과 종속성** | 별도 월 구독을 또 내거나, 코드를 외부 중간 클라우드에 맡기고 특정 도구에 묶입니다. | 무료·Apache-2.0 오픈소스입니다. 기존 AI 구독과 설치된 CLI를 그대로 쓰며 언제든 터미널로 돌아갈 수 있습니다. |

## Dure로 얻는 것

### 여러 군데 퍼져 있는 AI 서비스·계정·에이전트를 하나의 앱으로

클로드(Claude Code), 챗지피티(Codex), 안티그래비티(Antigravity), 제미나이(Gemini CLI), 커서(Cursor CLI), 그록 빌드(Grok Build)까지—각각 다른 앱과 터미널에 흩어져 있던 AI 서비스와 여러 계정을 하나의 앱에서 쓰고 관리합니다. Claude Code·Codex·Antigravity 계정을 모두 등록해 래퍼 스크립트 없이 에이전트·프로젝트마다 원하는 계정을 지정·고정(**Keep on this account** / `dure run --no-recovery`)하고, 계정별 5시간·주간 남은 한도를 실시간으로 확인합니다.

작업 도중 한 계정이 한도에 닿아도 다른 계정으로 옮겨 같은 대화를 그대로 이어 갈 수 있습니다. **자동 계정 복구(Beta)**를 켜면 팀·기업 계정은 같은 조직 안에서만 안전하게 전환되며, 한도에 걸린 계정도 초기화 몇 분 뒤 중단된 작업을 자동으로 한 번 이어서 재개할 수 있습니다.

[코딩 에이전트와 계정 →](https://docs.dureai.dev/ko/providers) · [자동 계정 복구 · Beta](https://docs.dureai.dev/ko/providers#사용량과-한도-확인) · [클로드 다계정 가이드](https://www.dureai.dev/ko/guides/claude-code-multiple-accounts/) · [프로젝트별 클로드 계정 분리](https://www.dureai.dev/ko/guides/claude-code-accounts-per-project/) · [Codex 여러 계정 가이드](https://www.dureai.dev/ko/guides/codex-multiple-accounts/) · [Antigravity 다계정 가이드](https://www.dureai.dev/ko/guides/antigravity-multiple-accounts/)

### 터미널을 지켜보지 않고, 메신저처럼 일 맡기기

로그가 계속 올라오는 터미널 탭 여러 개를 지켜볼 필요가 없습니다. **작업**(Work) 화면에서 동료에게 말하듯 채팅으로 일을 맡기고, 작업 중에도 바로 말을 걸어 방향을 바꿉니다. 승인 요청이나 질문은 카드로 나타나 그 자리에서 답하고, 필요할 때만 **작업 보기**를 눌러 전체 터미널 세션을 열어 봅니다.

[답하는 방법 →](https://docs.dureai.dev/ko/introduction#답하는-방법)

### 에이전트 여러 개 대신, 리드 한 명과만 대화

큰 목표를 리드 에이전트 하나에 넘기고 그 리드하고만 이야기하세요. 리드가 일을 이슈로 나누고, 코드가 겹치지 않게 각자의 Git worktree에서 워커들을 실행해 챙긴 뒤 통과한 PR과 결과 보고서 한 장으로 정리해 가져옵니다. 에이전트도 당신과 같은 `dure` CLI를 씁니다.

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

[리드 에이전트로 팀 운영하기 →](https://docs.dureai.dev/ko/lead-agent-team) · [멀티 에이전트 하네스 가이드](https://www.dureai.dev/ko/guides/build-a-multi-agent-harness/) · [CLI 실행과 예약](https://docs.dureai.dev/ko/cli-and-automation) · [메시지와 판단 요청](https://docs.dureai.dev/ko/orchestration)

### 어느 서버에서 돌든 한 목록, 밖에서는 iPhone으로 바로 승인

내 컴퓨터와 SSH 원격 서버의 에이전트를 한 목록에서 같은 방식으로 다룹니다. QR 코드로 iPhone을 Mac과 페어링해 두면 어떤 에이전트가 기다리는지 알림을 받고, 자리를 비운 상태에서도 내용을 확인해 바로 승인하고 다음 일을 보낼 수 있습니다.

[폰에서 Dure 쓰기 →](https://docs.dureai.dev/ko/settings#폰에서-dure-쓰기) · [SSH·iPhone 가이드](https://www.dureai.dev/ko/guides/run-coding-agents-over-ssh-from-iphone/) · [App Store](https://apps.apple.com/app/id6813029287) · [SSH 설정](https://docs.dureai.dev/ko/remote-and-ssh)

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

**Claude Code · Codex · Antigravity · Gemini CLI · Cursor CLI · Grok Build · Kimi Code · OpenCode · Pi**

설치된 코딩 에이전트 CLI와 기존 프로바이더 계정을 그대로 사용하세요. 모델 이용권, 구독, 사용 요금은 각 프로바이더에서 관리합니다.

실시간 5시간·주간 한도 확인과 앱 내 다중 계정 전환은 현재 **Claude Code**, **Codex**, **Antigravity**를 지원하며, 다른 CLI는 설정된 로그인을 그대로 씁니다. Claude Code, Codex, OpenCode, Pi, Antigravity는 설치된 런타임이 지원할 때 구조화된 채팅 통합을 제공합니다. 터미널, 대화 기록, 이어하기, 계정 기능은 프로바이더마다 다릅니다. [프로바이더별 기능 확인 →](https://docs.dureai.dev/ko/providers)

## 쓰던 에이전트에게 물어보세요

지금 쓰는 Claude Code, Codex, Gemini CLI에 붙여넣어 보세요. 짧은 [안내 문서](https://www.dureai.dev/start.md)([전체 요약 문서](https://www.dureai.dev/llms-full.txt))를 읽고 내 작업 방식에 맞는지 먼저 알려 줍니다.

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
| Android · ARM64 | [APK 프리뷰 다운로드](https://github.com/hebbianai/hebbian-releases/releases/download/android-v0.2.4/Dure_0.2.4_android_arm64.apk) · Android 7.0 이상, 최신 Android System WebView 필요. 에뮬레이터 검증 완료 · 실제 기기 미검증. 0.1.4의 **기기 초기화**는 아무것도 지우지 않았습니다. 사용한 적이 있다면 페어링한 컴퓨터마다 **설정 → 휴대폰 → 등록된 기기**에서 그 휴대폰을 등록 해제하고, 직접 추가한 서버에서는 그 휴대폰의 키를 지우세요. |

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

**모든 AI 에이전트를 하나의 앱에.**

[Dure 다운로드](https://www.dureai.dev/download/mac/) · [문서 읽기](https://docs.dureai.dev/ko/introduction) · [dureai.dev](https://www.dureai.dev/ko/) · [X](https://x.com/hebbianai_) · [Discord](https://discord.gg/aTuRV6DXhb)

</div>
