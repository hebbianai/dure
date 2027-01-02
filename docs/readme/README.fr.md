<div align="center">

<a href="https://www.dureai.dev/">
  <img src="media/dure-logo.png" alt="Dure" width="88" height="88" />
</a>

# Dure

### Tous vos agents IA.<br>Une seule application.

Claude Code, Codex, Antigravity, Gemini, Cursor, Grok Build et tous vos comptes au même endroit.<br>
Confiez vos tâches par chat, déléguez à un agent chef et restez connecté depuis ordinateur, serveurs et iPhone.

**[Télécharger pour macOS](https://www.dureai.dev/download/mac/)** &nbsp;·&nbsp; [Site web](https://www.dureai.dev/) &nbsp;·&nbsp; [Documentation (anglais)](https://docs.dureai.dev/en/introduction) &nbsp;·&nbsp; [Guide pour agents](https://www.dureai.dev/start.md) &nbsp;·&nbsp; [X](https://x.com/hebbianai_) &nbsp;·&nbsp; [Discord](https://discord.gg/aTuRV6DXhb)

<sub>Apple Silicon · Linux bêta · App iPhone · Gardez vos outils de programmation en ligne de commande et vos comptes</sub>

[English](../../README.md) · [한국어](README.ko.md) · [简体中文](README.zh.md) · [日本語](README.ja.md) · [Español](README.es.md) · **Français** · [Português](README.pt.md)

<br>

<a href="https://docs.dureai.dev/en/introduction">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="media/work-dark.png" />
    <img src="media/work-light.png" alt="L'écran Travail de Dure : des agents de cinq sortes dans une même liste, une conversation avec l'un d'eux et la liste des comptes Claude avec la part utilisée de chaque limite" width="960" />
  </picture>
</a>

<sub>L'écran Travail, rendu avec l'interface de l'application et un projet d'exemple.<br>Les agents, comptes, messages et fichiers sont des données de démonstration ; la version téléchargée peut différer.</sub>

</div>

## Ce que vous y gagnez

### Tous vos agents et tous vos comptes, au même endroit

Claude Code, Codex, Gemini CLI et d'autres tournent côte à côte dans une même liste, chacun avec votre propre connexion. Ajoutez tous vos comptes Claude Code et Codex, choisissez-en un pour chaque agent et voyez ce qu'il reste de chaque limite. Quand un compte atteint sa limite, passez l'agent sur un autre : la même conversation continue. Dure peut faire ce changement pour vous (bêta).

[Agents de programmation et comptes →](https://docs.dureai.dev/en/providers) · [Récupération automatique des comptes · Beta](https://docs.dureai.dev/en/providers#read-usage-and-limits)

### Confiez du travail comme vous écrivez à une personne

Choisissez un agent dans **Travail** (Work) et écrivez-lui comme à un collègue : une tâche, une correction, une question. Il travaille dans sa propre session et répond dans la même conversation par un résultat, une question ou un fichier : vous n'êtes pas dans une session où l'IA parle sans fin. Écrivez-lui encore pendant qu'il travaille, votre message lui parvient quand même. Une approbation ou une question de sa part s'affiche sous forme de carte, à laquelle vous répondez sur-le-champ, et **Voir son travail** ouvre toute la session quand vous le voulez.

[Comment répondre →](https://docs.dureai.dev/en/introduction#how-you-answer)

### Des agents qui gèrent des agents

Donnez un objectif à un agent et ne parlez qu'à lui. L'agent chef découpe le travail en issues, lance un worker pour chacune dans son propre worktree Git, les fait avancer, fusionne les pull requests qui passent et termine par un seul rapport. Les agents utilisent la même CLI `dure` que vous.

```sh
# Un agent chef et ses workers :
dure run --provider claude \
  --lead "Close the three open onboarding issues (#118, #119, #121). Cap: 2 workers."

# Un agent, depuis un script :
dure run --provider codex --worktree readme-review \
  "Review the README against the code. Do not change files."

# Ce qu'un agent exécute quand il a quelque chose pour vous :
dure notify --file ./review.md "The README review is done. Two links are broken."
```

[Diriger une équipe avec un agent chef →](https://docs.dureai.dev/en/lead-agent-team) · [Exécutions et planifications en CLI](https://docs.dureai.dev/en/cli-and-automation) · [Messages et décisions](https://docs.dureai.dev/en/orchestration)

### Depuis votre téléphone ou votre ordinateur, sur n'importe quelle machine

Les agents de ce Mac et ceux de vos serveurs en SSH sont dans une même liste, et vous leur confiez du travail de la même façon. Associez votre iPhone à votre Mac par QR code et faites-le aussi de là : le téléphone liste vos agents, ouvre leurs conversations, leur envoie du travail et répond à leurs demandes d'approbation. L'alerte nomme l'agent et dit ce dont il a besoin.

[Utiliser Dure depuis votre téléphone →](https://docs.dureai.dev/en/settings#use-dure-from-your-phone) · [App Store](https://apps.apple.com/app/id6813029287) · [Configuration SSH](https://docs.dureai.dev/en/remote-and-ssh)

### Lancez de nombreux agents sans surveiller autant de terminaux

Vos agents viennent à vous. Quand l'un d'eux a terminé, a trouvé quelque chose ou a besoin de vous, il vous écrit dans **Travail** (Work) : un résultat, une question, un fichier. Les agents qui vous attendent passent en premier : vous n'avez jamais à les chercher.

[Lancez votre première tâche →](https://docs.dureai.dev/en/quickstart) · [Ce que vous voyez d'abord](https://docs.dureai.dev/en/introduction#what-you-see-first)

### Vos agents continuent

Quittez Dure, mettez-le à jour ou perdez la fenêtre : les agents continuent de tourner, et Dure vous les montre là où ils en sont à votre retour. Lancez-les sur ce Mac, sur vos serveurs en SSH ou sur un serveur qui exécute un backend Dure, où ils continuent pendant que votre Mac est en veille. Ils sont tous dans la même liste.

[Façons d'exécuter Dure →](https://docs.dureai.dev/en/ways-to-run) · [Sessions et reprise](https://docs.dureai.dev/en/session-model) · [Configuration SSH](https://docs.dureai.dev/en/remote-and-ssh)

### Open source, et à vous

Dure est gratuit et open source sous licence Apache-2.0. Il exécute les outils en ligne de commande que vous avez déjà installés, avec vos propres abonnements. Aucun compte Dure à créer : l'accès aux modèles, l'usage et la facturation restent entre vous et vos fournisseurs.

[Code source et licence](#périmètre-open-source) · [Confidentialité et données d’utilisation](https://docs.dureai.dev/en/privacy-and-telemetry)

### Et les terminaux sont à un clic

**Voir son travail** ouvre la session de l'agent à côté de sa conversation. **Spaces** est l'établi complet : des volets que vous divisez et disposez sur plusieurs bureaux et fenêtres, un worktree et une branche Git pour chaque tâche avec **⌘N**, et des diffs que vous commentez ligne par ligne avant de les renvoyer à l'agent.

<a href="https://raw.githubusercontent.com/hebbianai/dure/main/docs/readme/media/workspace-tour.mp4">
  <img src="media/workspace-tour.webp" alt="Dure avec Claude Code, Codex, Pi et un shell dans six volets, et les projets et sessions dans Spaces" width="880" />
</a>

<sub>**[▶ Voir Spaces en 29 secondes](https://raw.githubusercontent.com/hebbianai/dure/main/docs/readme/media/workspace-tour.mp4)** · Capture de l'application native, avec de vrais agents en ligne de commande dans un projet d'exemple. La liste des issues GitHub utilise des données de démonstration.</sub>

[Spaces et volets →](https://docs.dureai.dev/en/spaces-and-panes) · [Travail en parallèle avec les worktrees](https://docs.dureai.dev/en/first-parallel-workflow) · [Revue et retours](https://docs.dureai.dev/en/review-and-feedback)

## Agents compatibles

**Claude Code · Codex · Pi · OpenCode · Gemini CLI · Kimi Code**

Utilisez les CLI d'agents déjà installées et vos comptes de fournisseur existants. L'accès aux modèles, les abonnements et les frais d'utilisation restent gérés par vos fournisseurs.

Claude Code, Codex, OpenCode, Pi et Antigravity disposent d'intégrations de chat structuré lorsque l'environnement installé les prend en charge. Les fonctions de terminal, d'historique, de reprise et de compte varient selon le fournisseur. [Consulter les capacités par fournisseur →](https://docs.dureai.dev/en/providers)

## Installation et disponibilité par plateforme

| Plateforme | Disponibilité actuelle |
| --- | --- |
| macOS · Apple Silicon | [Téléchargement officiel](https://www.dureai.dev/download/mac/) |
| Windows | Code disponible ; validation native de bureau et installateur public en attente. |
| Linux · x86_64, arm64 | Bêta publique : [téléchargez](https://www.dureai.dev/download/#linux) le paquet AppImage ou Debian, mis à jour depuis l’application. [Installer sous Linux](https://docs.dureai.dev/en/install#install-on-linux) · [limites](https://docs.dureai.dev/en/install#linux-beta-limits) |
| iOS | [App Store](https://apps.apple.com/app/id6813029287) (iPhone ; se jumelle avec l’app macOS). |
| Android · ARM64 | [Télécharger l’APK en préversion](https://github.com/hebbianai/hebbian-releases/releases/download/android-v0.2.4/Dure_0.2.4_android_arm64.apk) · Android 7.0 ou version ultérieure, avec Android System WebView à jour. Testé sur émulateur ; validation sur appareil physique en attente. Dans la version 0.1.4, **Reset device** ne supprimait rien : si vous l’avez utilisé, retirez ce téléphone dans **Paramètres → Téléphone → Appareils enregistrés** sur chaque ordinateur appairé et supprimez sa clé des serveurs ajoutés à la main. |

Pour compiler les sources et consulter la couverture de vérification, voir le [guide de développement par plateforme](../../CONTRIBUTING.md#platforms).

### Commencer sur votre Mac

1. **[Téléchargez Dure pour macOS](https://www.dureai.dev/download/mac/)** sur un Mac Apple Silicon. Ouvrez l'image disque et déplacez l'application dans **Applications**.
2. Installez au moins une CLI d'agent compatible et connectez-vous à votre compte. Suivez le [guide d'installation](https://docs.dureai.dev/en/install), y compris les consignes de sécurité macOS.
3. Ouvrez dans Dure un projet Git que vous connaissez. Appuyez sur **⌘N**, commencez par une petite tâche et suivez-la dans **Travail**.

<details>
<summary>Quelques limites à connaître</summary>

- **Les worktrees séparent les fichiers, pas les permissions.** Ce ne sont pas des bacs à sable de sécurité : ils n'isolent ni les identifiants, ni les processus, ni l'accès au réseau. Des conflits restent possibles lors de l'intégration des changements.
- **L'hôte doit rester actif.** Les sessions gérées peuvent continuer sans la fenêtre de l'application tant que le processus hôte et la machine fonctionnent. Un redémarrage termine le processus d'origine ; la récupération en crée un autre.
- **La revue reste nécessaire.** Vérifiez les permissions de l'agent, les modifications et les résultats de validation avant d'accepter le travail. Le changement de compte et les sessions distantes ont des limites liées aux fournisseurs et à l'environnement d'exécution.

[Sessions et récupération](https://docs.dureai.dev/en/session-model) · [SSH](https://docs.dureai.dev/en/remote-and-ssh) · [Travailler en sécurité](https://docs.dureai.dev/en/current-limits)

</details>

### Installer un environnement de développement

Sur un Mac Apple Silicon, installez Git, Xcode Command Line Tools, la [version de Node fixée par le dépôt](../../.node-version) et [rustup](https://rustup.rs/), puis exécutez :

```sh
git clone https://github.com/hebbianai/dure.git
cd dure
corepack enable
pnpm install --frozen-lockfile
pnpm app:dev
```

Ces commandes préparent le moteur d’exécution et la CLI, puis lancent l’application de développement. La première compilation native peut prendre du temps. Pour savoir ce que vous pouvez compiler et tester sur votre système d’exploitation, commencez par le [guide de contribution](../../CONTRIBUTING.md#start-here). Consultez le [guide d’installation pour le développement](../../CONTRIBUTING.md#development-installation) pour installer la `.app` locale, configurer les outils et travailler sur Windows/Linux/iOS/Android.

## Périmètre open source

Copyright (C) 2026 [Hebbian AI](../../NOTICE).

Le code propre au projet publié ici pour le bureau, le mobile, le moteur d’exécution (dont Hmux), la CLI et les services est sous [licence Apache, version 2.0 (Apache-2.0)](../../LICENSE) ; les composants tiers conservent leurs licences et mentions. Vous pouvez utiliser, modifier et redistribuer le code selon ces licences. Toute redistribution doit conserver la licence, les mentions de droit d’auteur et le fichier [NOTICE](../../NOTICE), comme l’exige l’Apache-2.0. Les versions précédemment publiées sous MIT ou GPL-3.0-only restent disponibles selon ces conditions.

[TRADEMARK.md](../../TRADEMARK.md) décrit l'utilisation du nom, du logo et des icônes de Dure, ainsi que la distinction entre les versions communautaires et les versions officielles de Hebbian AI.

La licence du code n'inclut pas l'accès aux services exploités. Les clés de signature, les identifiants de déploiement et les documents commerciaux et opérationnels confidentiels restent privés.

## Contribuer

Consultez le [guide de contribution](../../CONTRIBUTING.md) et le [code de conduite](../../CODE_OF_CONDUCT.md), ou [signalez un bug ou proposez une fonctionnalité](https://github.com/hebbianai/dure/issues/new/choose). Pour les vulnérabilités, utilisez le canal privé indiqué dans la [politique de sécurité](../../SECURITY.md). Les documents de contribution et de communauté sont actuellement disponibles en anglais.

- **Notes de version:** [GitHub Releases](https://github.com/hebbianai/dure/releases)
- **Confidentialité et données d’utilisation:** [Confidentialité et données d’utilisation](https://docs.dureai.dev/en/privacy-and-telemetry)
- **Communauté:** [Discord](https://discord.gg/aTuRV6DXhb)
- **Actualités:** [X · @hebbianai_](https://x.com/hebbianai_)

---

<div align="center">

**Tous vos agents IA. Une seule application.**

[Télécharger Dure](https://www.dureai.dev/download/mac/) · [Lire la documentation](https://docs.dureai.dev/en/introduction) · [dureai.dev](https://www.dureai.dev/) · [X](https://x.com/hebbianai_) · [Discord](https://discord.gg/aTuRV6DXhb)

</div>
