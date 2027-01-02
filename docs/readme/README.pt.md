<div align="center">

<a href="https://www.dureai.dev/">
  <img src="media/dure-logo.png" alt="Dure" width="88" height="88" />
</a>

# Dure

### Todos os seus agentes de IA.<br>Um só app.

Claude Code, Codex, Antigravity, Gemini, Cursor, Grok Build e todas as suas contas em um só lugar.<br>
Converse com agentes por chat, delegue para um líder e continue conectado no desktop, em servidores e no iPhone.

**[Baixar para macOS](https://www.dureai.dev/download/mac/)** &nbsp;·&nbsp; [Site](https://www.dureai.dev/) &nbsp;·&nbsp; [Documentação (inglês)](https://docs.dureai.dev/en/introduction) &nbsp;·&nbsp; [Guia para agentes](https://www.dureai.dev/start.md) &nbsp;·&nbsp; [X](https://x.com/hebbianai_) &nbsp;·&nbsp; [Discord](https://discord.gg/aTuRV6DXhb)

<sub>Apple Silicon · Linux beta · App para iPhone · Use suas CLIs de agentes de programação e suas contas de sempre</sub>

[English](../../README.md) · [한국어](README.ko.md) · [简体中文](README.zh.md) · [日本語](README.ja.md) · [Español](README.es.md) · [Français](README.fr.md) · **Português**

<br>

<a href="https://docs.dureai.dev/en/introduction">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="media/work-dark.png" />
    <img src="media/work-light.png" alt="A tela Trabalho do Dure: agentes de cinco tipos em uma única lista, uma conversa com um deles e a lista de contas do Claude com o uso de cada limite" width="960" />
  </picture>
</a>

<sub>A tela Trabalho, desenhada com a interface do próprio app e um projeto de exemplo.<br>Os agentes, contas, mensagens e arquivos são dados de demonstração; a versão baixada pode ser diferente.</sub>

</div>

## O que você ganha

### Todos os seus agentes e todas as suas contas, em um só lugar

Claude Code, Codex, Gemini CLI e outros rodam lado a lado em uma única lista, cada um com o seu próprio login. Adicione todas as suas contas do Claude Code e do Codex, escolha uma para cada agente e veja quanto resta de cada limite. Quando uma conta atinge o limite, mova o agente para outra e a mesma conversa continua. O Dure pode fazer essa troca por você (beta).

[Agentes de programação e contas →](https://docs.dureai.dev/en/providers) · [Recuperação automática de contas · Beta](https://docs.dureai.dev/en/providers#read-usage-and-limits)

### Passe trabalho como você escreve a uma pessoa

Escolha um agente em **Trabalho** (Work) e escreva para ele como para um colega: uma tarefa, uma correção, uma pergunta. Ele trabalha na própria sessão e responde na mesma conversa com um resultado, uma pergunta ou um arquivo, então você não fica dentro de uma sessão em que a IA fala sem parar. Escreva de novo enquanto ele está ocupado e a mensagem chega do mesmo jeito. Uma aprovação ou uma pergunta dele aparece como um cartão que você responde na hora, e **Ver o trabalho** abre a sessão inteira quando você quiser.

[Como responder →](https://docs.dureai.dev/en/introduction#how-you-answer)

### Agentes que gerenciam agentes

Dê um objetivo a um agente e fale só com ele. O líder divide o trabalho em issues, inicia um worker para cada uma em seu próprio worktree do Git, mantém todos em andamento, faz o merge dos pull requests que passam e termina com um único relatório. Os agentes usam a mesma CLI `dure` que você.

```sh
# Um líder e seus workers:
dure run --provider claude \
  --lead "Close the three open onboarding issues (#118, #119, #121). Cap: 2 workers."

# Um agente, a partir de um script:
dure run --provider codex --worktree readme-review \
  "Review the README against the code. Do not change files."

# O que um agente executa quando tem algo para você:
dure notify --file ./review.md "The README review is done. Two links are broken."
```

[Conduza uma equipe com um agente líder →](https://docs.dureai.dev/en/lead-agent-team) · [Execuções e agendamentos pela CLI](https://docs.dureai.dev/en/cli-and-automation) · [Mensagens e decisões](https://docs.dureai.dev/en/orchestration)

### Do celular ou do desktop, em qualquer máquina

Os agentes deste Mac e os dos seus servidores via SSH ficam em uma mesma lista, e você passa trabalho a todos do mesmo jeito. Pareie o iPhone com o Mac por QR code e faça isso também de lá: o celular lista seus agentes, abre as conversas, envia trabalho e responde às aprovações. O alerta diz qual agente é e do que ele precisa.

[Use o Dure pelo telefone →](https://docs.dureai.dev/en/settings#use-dure-from-your-phone) · [App Store](https://apps.apple.com/app/id6813029287) · [Configuração de SSH](https://docs.dureai.dev/en/remote-and-ssh)

### Rode muitos agentes sem vigiar muitos terminais

Seus agentes vêm até você. Quando um termina, encontra algo ou precisa de você, ele escreve em **Trabalho** (Work): um resultado, uma pergunta, um arquivo. Os agentes que esperam por você aparecem primeiro, então você nunca precisa procurar.

[Comece sua primeira tarefa →](https://docs.dureai.dev/en/quickstart) · [O que você vê primeiro](https://docs.dureai.dev/en/introduction#what-you-see-first)

### Seus agentes continuam trabalhando

Feche o Dure, atualize-o ou perca a janela: os agentes continuam rodando, e o Dure mostra onde eles estão quando você volta. Rode-os neste Mac, nos seus servidores por SSH ou em um servidor com um backend do Dure, onde eles seguem enquanto o Mac dorme. Todos ficam na mesma lista.

[Formas de executar o Dure →](https://docs.dureai.dev/en/ways-to-run) · [Sessões e recuperação](https://docs.dureai.dev/en/session-model) · [Configuração de SSH](https://docs.dureai.dev/en/remote-and-ssh)

### Código aberto e seu

O Dure é gratuito e de código aberto sob a licença Apache-2.0. Ele roda as CLIs de agentes de programação que você já instalou, nas suas próprias assinaturas. Não há conta do Dure para criar: acesso aos modelos, uso e cobranças ficam entre você e seus provedores.

[Código e licença](#escopo-do-código-aberto) · [Privacidade e dados de uso](https://docs.dureai.dev/en/privacy-and-telemetry)

### E os terminais estão a um clique

**Ver o trabalho** abre a sessão do agente ao lado da conversa. **Spaces** é a bancada completa: painéis que você divide e organiza em áreas de trabalho e janelas, um worktree e uma branch do Git para cada tarefa com **⌘N**, e diffs que você comenta linha a linha e devolve ao agente.

<a href="https://raw.githubusercontent.com/hebbianai/dure/main/docs/readme/media/workspace-tour.mp4">
  <img src="media/workspace-tour.webp" alt="Dure com Claude Code, Codex, Pi e um shell em seis painéis, com projetos e sessões no Spaces" width="880" />
</a>

<sub>**[▶ Veja o Spaces em 29 segundos](https://raw.githubusercontent.com/hebbianai/dure/main/docs/readme/media/workspace-tour.mp4)** · Gravação do aplicativo nativo com CLIs de agentes reais em um projeto de exemplo. A lista de issues do GitHub usa dados de demonstração.</sub>

[Spaces e painéis →](https://docs.dureai.dev/en/spaces-and-panes) · [Trabalho paralelo com worktrees](https://docs.dureai.dev/en/first-parallel-workflow) · [Revisão e feedback](https://docs.dureai.dev/en/review-and-feedback)

## Agentes compatíveis

**Claude Code · Codex · Pi · OpenCode · Gemini CLI · Kimi Code**

Use as CLIs de agentes já instaladas e suas contas de provedor existentes. O acesso aos modelos, as assinaturas e as cobranças de uso continuam com seus provedores.

Claude Code, Codex, OpenCode, Pi e Antigravity têm integrações de chat estruturado quando o ambiente instalado oferece suporte. Os recursos de terminal, histórico, retomada e contas variam conforme o provedor. [Consultar recursos por provedor →](https://docs.dureai.dev/en/providers)

## Instalação e situação por plataforma

| Plataforma | Disponibilidade atual |
| --- | --- |
| macOS · Apple Silicon | [Download oficial](https://www.dureai.dev/download/mac/) |
| Windows | Código disponível; validação nativa de desktop e instalador público pendentes. |
| Linux · x86_64, arm64 | Beta pública: [baixe](https://www.dureai.dev/download/#linux) o pacote AppImage ou Debian, atualizado pelo aplicativo. [Instalar no Linux](https://docs.dureai.dev/en/install#install-on-linux) · [limites](https://docs.dureai.dev/en/install#linux-beta-limits) |
| iOS | [App Store](https://apps.apple.com/app/id6813029287) (iPhone; funciona pareado com o app do macOS). |
| Android · ARM64 | [Baixar APK de prévia](https://github.com/hebbianai/hebbian-releases/releases/download/android-v0.2.4/Dure_0.2.4_android_arm64.apk) · Android 7.0 ou posterior com o Android System WebView atualizado. Testado em emulador; validação em dispositivos físicos pendente. Na versão 0.1.4, **Reset device** não removia nada: se você o usou, remova esse telefone em **Configurações → Telefone → Dispositivos registrados** em cada computador pareado e apague a chave dele dos servidores que você adicionou à mão. |

Para compilar a partir do código e consultar a cobertura de verificação, veja o [guia de desenvolvimento por plataforma](../../CONTRIBUTING.md#platforms).

### Comece no seu Mac

1. **[Baixe o Dure para macOS](https://www.dureai.dev/download/mac/)** em um Mac com Apple Silicon. Abra a imagem de disco e mova o app para **Aplicativos**.
2. Instale pelo menos uma CLI de agente compatível e entre na sua conta. Siga o [guia de instalação](https://docs.dureai.dev/en/install), incluindo as orientações de segurança do macOS.
3. Abra no Dure um projeto Git que você conheça. Pressione **⌘N**, comece com uma tarefa pequena e acompanhe em **Trabalho**.

<details>
<summary>Alguns limites importantes</summary>

- **Worktrees separam arquivos, não permissões.** Não são ambientes de isolamento de segurança: não isolam credenciais, processos ou acesso à rede. As alterações ainda podem entrar em conflito ao serem integradas.
- **O host precisa continuar ativo.** Sessões gerenciadas podem continuar sem a janela do app enquanto o processo host e a máquina estiverem em execução. Reiniciar a máquina encerra o processo original; a recuperação cria outro.
- **A revisão continua necessária.** Confira as permissões do agente, as alterações e os resultados de validação antes de aceitar o trabalho. A troca de contas e as sessões remotas têm limites conforme o provedor e o ambiente de execução.

[Sessões e recuperação](https://docs.dureai.dev/en/session-model) · [SSH](https://docs.dureai.dev/en/remote-and-ssh) · [Segurança do trabalho](https://docs.dureai.dev/en/current-limits)

</details>

### Instalar o ambiente de desenvolvimento

Em um Mac com Apple Silicon, instale Git, Xcode Command Line Tools, a [versão de Node fixada pelo repositório](../../.node-version) e [rustup](https://rustup.rs/). Depois execute:

```sh
git clone https://github.com/hebbianai/dure.git
cd dure
corepack enable
pnpm install --frozen-lockfile
pnpm app:dev
```

Esses comandos preparam o ambiente de execução e a CLI e iniciam o aplicativo de desenvolvimento. A primeira compilação nativa pode demorar. Para ver o que você pode compilar e testar no seu sistema operacional, comece pelo [guia de contribuição](../../CONTRIBUTING.md#start-here). Consulte o [guia de instalação para desenvolvimento](../../CONTRIBUTING.md#development-installation) para instalar a `.app` local, configurar as ferramentas e trabalhar no Windows/Linux/iOS/Android.

## Escopo do código aberto

Copyright (C) 2026 [Hebbian AI](../../NOTICE).

O código próprio de desktop, mobile, ambiente de execução (incluindo Hmux), CLI e serviços publicado aqui está sob a [Licença Apache, versão 2.0 (Apache-2.0)](../../LICENSE); componentes de terceiros mantêm suas licenças e avisos. Você pode usar, modificar e redistribuir o código conforme essas licenças. Ao redistribuir, mantenha a licença, os avisos de copyright e o arquivo [NOTICE](../../NOTICE), conforme exige a Apache-2.0. As versões publicadas anteriormente sob MIT ou GPL-3.0-only continuam disponíveis sob esses termos.

[TRADEMARK.md](../../TRADEMARK.md) descreve o uso do nome, logotipo e ícones do Dure e a distinção entre compilações da comunidade e compilações oficiais da Hebbian AI.

A licença do código não inclui acesso aos serviços operados. Chaves de assinatura, credenciais de implantação e registros comerciais e operacionais confidenciais permanecem privados.

## Contribuir

Consulte o [guia de contribuição](../../CONTRIBUTING.md) e o [código de conduta](../../CODE_OF_CONDUCT.md), ou [relate um erro ou proponha uma funcionalidade](https://github.com/hebbianai/dure/issues/new/choose). Para vulnerabilidades, use o canal privado da [política de segurança](../../SECURITY.md). Os documentos de contribuição e comunidade estão disponíveis por enquanto em inglês.

- **Notas de versão:** [GitHub Releases](https://github.com/hebbianai/dure/releases)
- **Privacidade e dados de uso:** [Privacidade e dados de uso](https://docs.dureai.dev/en/privacy-and-telemetry)
- **Comunidade:** [Discord](https://discord.gg/aTuRV6DXhb)
- **Novidades:** [X · @hebbianai_](https://x.com/hebbianai_)

---

<div align="center">

**Todos os seus agentes de IA. Um só app.**

[Baixar Dure](https://www.dureai.dev/download/mac/) · [Ler a documentação](https://docs.dureai.dev/en/introduction) · [dureai.dev](https://www.dureai.dev/) · [X](https://x.com/hebbianai_) · [Discord](https://discord.gg/aTuRV6DXhb)

</div>
