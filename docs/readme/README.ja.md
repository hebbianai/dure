<div align="center">

<a href="https://www.dureai.dev/">
  <img src="media/dure-logo.png" alt="Dure" width="88" height="88" />
</a>

# Dure

### すべての AI エージェントを、<br>ひとつのアプリに。

Claude Code、Codex、Antigravity、Gemini、Cursor、Grok Build とすべてのアカウントをひとつに。<br>
チャットで仕事を頼み、リードエージェントに任せ、デスクトップ・サーバー・iPhone から続けられます。

**[macOS 版をダウンロード](https://www.dureai.dev/download/mac/)** &nbsp;·&nbsp; [ウェブサイト](https://www.dureai.dev/) &nbsp;·&nbsp; [ドキュメント](https://docs.dureai.dev/jp/introduction) &nbsp;·&nbsp; [エージェント向けガイド](https://www.dureai.dev/start.md) &nbsp;·&nbsp; [X](https://x.com/hebbianai_) &nbsp;·&nbsp; [Discord](https://discord.gg/aTuRV6DXhb)

<sub>Apple Silicon · Linux ベータ版 · iPhone アプリ · 使い慣れたコーディングエージェント CLI とアカウントをそのまま</sub>

[English](../../README.md) · [한국어](README.ko.md) · [简体中文](README.zh.md) · **日本語** · [Español](README.es.md) · [Français](README.fr.md) · [Português](README.pt.md)

<br>

<a href="https://docs.dureai.dev/jp/introduction">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="media/work-dark.png" />
    <img src="media/work-light.png" alt="Dure の作業画面：5 種類のエージェントがひとつのリストに並び、そのうちの 1 つとの会話と、Claude アカウントごとの上限の使用状況が表示されている" width="960" />
  </picture>
</a>

<sub>アプリ自身のインターフェースをサンプルプロジェクトで描画した作業画面です。<br>エージェント、アカウント、メッセージ、ファイルはデモデータです。ダウンロード版とは表示が異なる場合があります。</sub>

</div>

## Dure で得られること

### すべてのエージェントとアカウントを、ひとつの場所に

Claude Code、Codex、Gemini CLI などがひとつのリストに並んで動き、どれもあなた自身のログインを使います。Claude Code と Codex は持っているアカウントをすべて追加でき、エージェントごとに選べて、それぞれの上限までの残りも確認できます。あるアカウントが上限に達したら、エージェントを別のアカウントに移してください。同じ会話がそのまま続きます。この切り替えを Dure に任せることもできます（ベータ）。

[コーディングエージェントとアカウント →](https://docs.dureai.dev/jp/providers) · [アカウントの自動復旧 · Beta](https://docs.dureai.dev/jp/providers#使用量と上限を確認する)

### 人にメッセージを送るように仕事を頼む

**作業**（Work）画面でエージェントを選び、同僚に送るようにメッセージを書きます。タスクでも、修正の指示でも、質問でもかまいません。エージェントは自分のセッションで作業し、結果や質問、ファイルを同じ会話に返します。AI が延々と話し続けるセッションの中で作業する必要はありません。エージェントが作業中に送ったメッセージもそのまま届きます。承認の依頼や質問はカードで表示され、その場で答えられます。すべてを見たいときは、**作業を表示**でセッションを開きます。

[返事のしかた →](https://docs.dureai.dev/jp/introduction#返事のしかた)

### エージェントを管理するエージェント

1 体のエージェントに目標を渡し、あとはそのエージェントとだけ話します。リードは作業を Issue に分け、Issue ごとにワーカーを専用の Git worktree で起動し、ワーカーが止まらないように進め、チェックを通ったプルリクエストをマージして、最後に 1 つのレポートにまとめます。エージェントも、あなたと同じ `dure` CLI を使います。

```sh
# リードとワーカー:
dure run --provider claude \
  --lead "Close the three open onboarding issues (#118, #119, #121). Cap: 2 workers."

# スクリプトからエージェントを 1 体:
dure run --provider codex --worktree readme-review \
  "Review the README against the code. Do not change files."

# 伝えたいことがあるときにエージェントが実行するコマンド:
dure notify --file ./review.md "The README review is done. Two links are broken."
```

[リードエージェントでチームを動かす →](https://docs.dureai.dev/jp/lead-agent-team) · [CLI 実行とスケジュール](https://docs.dureai.dev/jp/cli-and-automation) · [メッセージと判断の依頼](https://docs.dureai.dev/jp/orchestration)

### スマホからでもデスクトップからでも、どのマシンでも

この Mac のエージェントも、SSH でつないだサーバーのエージェントも同じリストに並び、同じやり方で仕事を頼めます。QR コードで iPhone を Mac とペアリングすれば、スマホからも同じことができます。スマホはエージェントを一覧し、会話を開き、仕事を送り、承認の依頼に答えます。通知には、どのエージェントが何を必要としているかが書かれています。

[スマホから Dure を使う →](https://docs.dureai.dev/jp/settings#スマホから-dure-を使う) · [App Store](https://apps.apple.com/app/id6813029287) · [SSH の設定](https://docs.dureai.dev/jp/remote-and-ssh)

### ターミナルを見張らずに、何体でも動かす

エージェントのほうから知らせに来ます。作業が終わったとき、何かを見つけたとき、あなたが必要なとき、**作業**（Work）画面に結果や質問、ファイルを送ってきます。あなたを待っているエージェントが先頭に並ぶので、探し回る必要はありません。

[最初のタスクを始める →](https://docs.dureai.dev/jp/quickstart) · [最初に見る画面](https://docs.dureai.dev/jp/introduction#最初に見る画面)

### エージェントは止まらない

Dure を終了しても、アップデートしても、ウィンドウを閉じても、エージェントは動き続けます。戻ってくると、Dure が今の状態をそのまま表示します。この Mac でも、SSH でつないだ自分のサーバーでも、Dure バックエンドを動かしているサーバーでも実行できます。サーバー上のエージェントは Mac がスリープしている間も作業を続けます。すべて同じリストに並びます。

[Dure の実行方法 →](https://docs.dureai.dev/jp/ways-to-run) · [セッションと復旧](https://docs.dureai.dev/jp/session-model) · [SSH の設定](https://docs.dureai.dev/jp/remote-and-ssh)

### オープンソースで、あなたのもの

Dure は無料で、Apache-2.0 のオープンソースです。インストール済みのコーディングエージェント CLI を、あなた自身のサブスクリプションで動かします。Dure のアカウントを作る必要はありません。モデルの利用、使用量、料金は、あなたとプロバイダーの間だけのものです。

[ソースとライセンス](#オープンソースの範囲) · [プライバシーと使用データ](https://docs.dureai.dev/jp/privacy-and-telemetry)

### ターミナルはワンクリックで

**作業を表示**を押すと、会話の横にエージェント自身のセッションが開きます。**Spaces** は作業台そのものです。ペインを分割してデスクトップやウィンドウに並べ、**⌘N** でタスクごとに Git worktree とブランチを用意し、diff に行単位でコメントしてエージェントに送り返せます。

<a href="https://raw.githubusercontent.com/hebbianai/dure/main/docs/readme/media/workspace-tour.mp4">
  <img src="media/workspace-tour.webp" alt="Claude Code、Codex、Pi とシェルを6つのペインに配置し、Spaces にプロジェクトとセッションを表示した Dure" width="880" />
</a>

<sub>**[▶ 29秒で見る Spaces](https://raw.githubusercontent.com/hebbianai/dure/main/docs/readme/media/workspace-tour.mp4)** · サンプルプロジェクトで実際のコーディングエージェント CLI を動かしたネイティブアプリの映像です。GitHub の Issue 一覧はデモデータです。</sub>

[Spaces とペイン →](https://docs.dureai.dev/jp/spaces-and-panes) · [worktree で並列作業](https://docs.dureai.dev/jp/first-parallel-workflow) · [レビューとフィードバック](https://docs.dureai.dev/jp/review-and-feedback)

## 対応エージェント

**Claude Code · Codex · Pi · OpenCode · Gemini CLI · Kimi Code**

インストール済みのコーディングエージェント CLI と既存のプロバイダーアカウントを利用できます。モデルへのアクセス、サブスクリプション、利用料金は各プロバイダーが管理します。

Claude Code、Codex、OpenCode、Pi、Antigravity は、インストールされたランタイムが対応している場合に構造化チャットを利用できます。ターミナル、履歴、再開、アカウントの機能はプロバイダーによって異なります。 [プロバイダー別の機能を確認 →](https://docs.dureai.dev/jp/providers)

## インストールとプラットフォームの状況

| プラットフォーム | 現在の提供範囲 |
| --- | --- |
| macOS · Apple Silicon | [公式ダウンロード](https://www.dureai.dev/download/mac/) |
| Windows | ソース公開済み。ネイティブデスクトップの検証と公開インストーラーは準備中です。 |
| Linux · x86_64, arm64 | 公開ベータ版: AppImage または Debian パッケージを[ダウンロード](https://www.dureai.dev/download/#linux)すると、アプリから更新できます。[Linux にインストールする](https://docs.dureai.dev/jp/install#linux-にインストールする) · [制限](https://docs.dureai.dev/jp/install#linux-ベータ版の制限) |
| iOS | [App Store](https://apps.apple.com/app/id6813029287)（iPhone。macOS アプリとペアリングして使います）。 |
| Android · ARM64 | [プレビュー版 APK をダウンロード](https://github.com/hebbianai/hebbian-releases/releases/download/android-v0.2.4/Dure_0.2.4_android_arm64.apk) · Android 7.0 以降（最新の Android System WebView が必要）。エミュレーターで検証済み。実機検証は未実施です。0.1.4 の **Reset device** では何も削除されませんでした。使ったことがある場合は、ペアリングした各コンピューターの**設定 → スマートフォン → 登録済みの端末**でそのスマートフォンの登録を解除し、手動で追加したサーバーからはその鍵を削除してください。 |

ソースからのビルドと検証範囲は[プラットフォーム別の開発ガイド](../../CONTRIBUTING.md#platforms)をご覧ください。

### Mac で始める

1. Apple Silicon Mac で **[macOS 版 Dure をダウンロード](https://www.dureai.dev/download/mac/)**します。ディスクイメージを開き、アプリを**アプリケーション**フォルダに移動します。
2. 対応するコーディングエージェント CLI をひとつ以上インストールし、ログインします。macOS のセキュリティ案内を含む[インストールガイド](https://docs.dureai.dev/jp/install)を確認してください。
3. Dure で使い慣れた Git プロジェクトを開きます。**⌘N** を押して小さなタスクから始め、**作業**画面で見守りましょう。

<details>
<summary>知っておきたい境界</summary>

- **Worktree が分けるのはファイルであり、権限ではありません。** セキュリティサンドボックスではなく、認証情報、プロセス、ネットワークアクセスは隔離されません。変更を統合するときに競合することもあります。
- **ホストが動いている必要があります。** ホストプロセスとマシンが稼働している間、管理対象セッションはアプリのウィンドウと独立して実行を続けられます。再起動すると元のプロセスは終了し、復旧では代わりのプロセスを作成します。
- **レビューは引き続き必要です。** 作業を受け入れる前に、エージェントの権限、変更内容、検証結果を確認してください。アカウント切り替えとリモートセッションの動作には、プロバイダーやランタイムごとの制約があります。

[セッションと復旧](https://docs.dureai.dev/jp/session-model) · [SSH](https://docs.dureai.dev/jp/remote-and-ssh) · [安全に作業するために](https://docs.dureai.dev/jp/current-limits)

</details>

### ソースから開発環境をセットアップ

Apple Silicon Mac に Git、Xcode Command Line Tools、[指定の Node バージョン](../../.node-version)、[rustup](https://rustup.rs/) をインストールし、次を実行します。

```sh
git clone https://github.com/hebbianai/dure.git
cd dure
corepack enable
pnpm install --frozen-lockfile
pnpm app:dev
```

開発用ランタイムと CLI を準備してアプリを起動します。初回のネイティブビルドには時間がかかる場合があります。お使いの OS でビルド・テストできる範囲は、まず[コントリビューションガイド](../../CONTRIBUTING.md#start-here)で確認してください。ローカル `.app` のインストール、ツール設定、Windows/Linux/iOS/Android の手順は[開発環境のインストールガイド](../../CONTRIBUTING.md#development-installation)を参照してください。

## オープンソースの範囲

Copyright (C) 2026 [Hebbian AI](../../NOTICE).

このリポジトリで公開するデスクトップ、モバイル、ランタイム（Hmux を含む）、CLI、サービスの独自コードは [Apache License バージョン 2.0（Apache-2.0）](../../LICENSE)で提供されます。サードパーティのライセンスと表示は維持され、各ライセンスに従って使用、変更、再配布できます。再配布する場合は、Apache-2.0 の定めに従ってライセンス、著作権表示、[NOTICE](../../NOTICE) ファイルを保持してください。以前に MIT または GPL-3.0-only で公開されたバージョンには、引き続きその条件が適用されます。

Dure の名称、ロゴ、アプリアイコン、およびコミュニティビルドと Hebbian AI の公式ビルドの区別は [TRADEMARK.md](../../TRADEMARK.md) に記載しています。

ソースのライセンスに運営サービスへのアクセス権は含まれません。署名鍵、デプロイ用の認証情報、機密の事業・運営記録は非公開です。

## 貢献する

[貢献ガイド](../../CONTRIBUTING.md)と[行動規範](../../CODE_OF_CONDUCT.md)をご確認ください。[不具合の報告や機能の提案](https://github.com/hebbianai/dure/issues/new/choose)も歓迎します。脆弱性は[セキュリティポリシー](../../SECURITY.md)に記載された非公開の窓口へご報告ください。貢献・運営に関する文書は現在英語で提供しています。

- **リリースノート:** [GitHub Releases](https://github.com/hebbianai/dure/releases)
- **プライバシーと使用データ:** [プライバシーと使用データ](https://docs.dureai.dev/jp/privacy-and-telemetry)
- **コミュニティ:** [Discord](https://discord.gg/aTuRV6DXhb)
- **最新情報:** [X · @hebbianai_](https://x.com/hebbianai_)

---

<div align="center">

**すべての AI エージェントを、ひとつのアプリに。**

[Dure をダウンロード](https://www.dureai.dev/download/mac/) · [ドキュメントを読む](https://docs.dureai.dev/jp/introduction) · [dureai.dev](https://www.dureai.dev/) · [X](https://x.com/hebbianai_) · [Discord](https://discord.gg/aTuRV6DXhb)

</div>
