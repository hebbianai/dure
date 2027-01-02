<div align="center">

<a href="https://www.dureai.dev/">
  <img src="media/dure-logo.png" alt="Dure" width="88" height="88" />
</a>

# Dure

### Todos tus agentes de IA.<br>Una sola app.

Claude Code, Codex, Antigravity, Gemini, Cursor, Grok Build y todas tus cuentas en un solo lugar.<br>
Escribe a los agentes en un chat, delega en un líder y mantente conectado desde escritorio, servidores y iPhone.

**[Descargar para macOS](https://www.dureai.dev/download/mac/)** &nbsp;·&nbsp; [Sitio web](https://www.dureai.dev/) &nbsp;·&nbsp; [Documentación (inglés)](https://docs.dureai.dev/en/introduction) &nbsp;·&nbsp; [Guía para agentes](https://www.dureai.dev/start.md) &nbsp;·&nbsp; [X](https://x.com/hebbianai_) &nbsp;·&nbsp; [Discord](https://discord.gg/aTuRV6DXhb)

<sub>Apple Silicon · Linux beta · App para iPhone · Usa tus CLI de agentes de programación y tus cuentas habituales</sub>

[English](../../README.md) · [한국어](README.ko.md) · [简体中文](README.zh.md) · [日本語](README.ja.md) · **Español** · [Français](README.fr.md) · [Português](README.pt.md)

<br>

<a href="https://docs.dureai.dev/en/introduction">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="media/work-dark.png" />
    <img src="media/work-light.png" alt="La pantalla Trabajo de Dure: agentes de cinco tipos en una sola lista, una conversación con uno de ellos y la lista de cuentas de Claude con el uso de cada límite" width="960" />
  </picture>
</a>

<sub>La pantalla Trabajo, dibujada con la interfaz de la propia app y un proyecto de ejemplo.<br>Los agentes, las cuentas, los mensajes y los archivos son datos de demostración; la versión descargada puede diferir.</sub>

</div>

## Lo que ganas

### Todos tus agentes y todas tus cuentas, en un solo lugar

Claude Code, Codex, Gemini CLI y otros se ejecutan lado a lado en una sola lista, cada uno con tu propia sesión. Añade todas tus cuentas de Claude Code y Codex, elige una para cada agente y mira cuánto queda de cada límite. Cuando una cuenta llega a su límite, mueve el agente a otra y la misma conversación continúa. Dure puede hacer ese cambio por ti (beta).

[Agentes de programación y cuentas →](https://docs.dureai.dev/en/providers) · [Recuperación automática de cuentas · Beta](https://docs.dureai.dev/en/providers#read-usage-and-limits)

### Da trabajo como le escribes a una persona

Elige un agente en **Trabajo** (Work) y escríbele como a un compañero: una tarea, una corrección, una pregunta. Trabaja en su propia sesión y responde en la misma conversación con un resultado, una pregunta o un archivo, así que no estás dentro de una sesión donde la IA habla sin parar. Escríbele otra vez mientras está ocupado y tu mensaje le llega igual. Una aprobación o una pregunta suya aparece como una tarjeta que respondes en el momento, y **Ver su trabajo** abre la sesión entera cuando la quieras.

[Cómo respondes →](https://docs.dureai.dev/en/introduction#how-you-answer)

### Agentes que gestionan agentes

Dale un objetivo a un agente y habla solo con él. El líder divide el trabajo en issues, inicia un trabajador para cada una en su propio worktree de Git, los mantiene en marcha, fusiona las pull requests que pasan y termina con un único informe. Los agentes usan la misma CLI `dure` que tú.

```sh
# Un líder y sus trabajadores:
dure run --provider claude \
  --lead "Close the three open onboarding issues (#118, #119, #121). Cap: 2 workers."

# Un agente, desde un script:
dure run --provider codex --worktree readme-review \
  "Review the README against the code. Do not change files."

# Lo que ejecuta un agente cuando tiene algo para ti:
dure notify --file ./review.md "The README review is done. Two links are broken."
```

[Dirige un equipo con un agente líder →](https://docs.dureai.dev/en/lead-agent-team) · [Ejecuciones y programaciones de CLI](https://docs.dureai.dev/en/cli-and-automation) · [Mensajes y decisiones](https://docs.dureai.dev/en/orchestration)

### Desde tu teléfono o tu escritorio, en cualquier máquina

Los agentes de este Mac y los de tus servidores por SSH están en una misma lista, y a todos les das trabajo de la misma forma. Empareja tu iPhone con tu Mac mediante un código QR y hazlo también desde ahí: el teléfono muestra tus agentes, abre sus conversaciones, les envía trabajo y responde a sus aprobaciones. La alerta nombra al agente y dice qué necesita.

[Usa Dure desde tu teléfono →](https://docs.dureai.dev/en/settings#use-dure-from-your-phone) · [App Store](https://apps.apple.com/app/id6813029287) · [Configuración de SSH](https://docs.dureai.dev/en/remote-and-ssh)

### Ejecuta muchos agentes sin vigilar muchas terminales

Tus agentes acuden a ti. Cuando uno termina, encuentra algo o te necesita, te escribe en **Trabajo** (Work): un resultado, una pregunta, un archivo. Los agentes que te esperan aparecen primero, así que nunca tienes que ir a buscarlos.

[Empieza tu primera tarea →](https://docs.dureai.dev/en/quickstart) · [Lo primero que ves](https://docs.dureai.dev/en/introduction#what-you-see-first)

### Tus agentes siguen trabajando

Cierra Dure, actualízalo o pierde la ventana: los agentes siguen en marcha, y Dure te los muestra donde están cuando vuelves. Ejecútalos en este Mac, en tus servidores por SSH o en un servidor con un backend de Dure, donde continúan mientras tu Mac duerme. Todos están en la misma lista.

[Formas de ejecutar Dure →](https://docs.dureai.dev/en/ways-to-run) · [Sesiones y recuperación](https://docs.dureai.dev/en/session-model) · [Configuración de SSH](https://docs.dureai.dev/en/remote-and-ssh)

### Código abierto y tuyo

Dure es gratuito y de código abierto bajo Apache-2.0. Ejecuta las CLI de agentes de programación que ya tienes instaladas, con tus propias suscripciones. No hay ninguna cuenta de Dure que crear: el acceso a los modelos, el uso y los cargos quedan entre tú y tus proveedores.

[Código y licencia](#alcance-del-código-abierto) · [Privacidad y datos de uso](https://docs.dureai.dev/en/privacy-and-telemetry)

### Y las terminales están a un clic

**Ver su trabajo** abre la sesión del agente junto a su conversación. **Spaces** es el banco de trabajo completo: paneles que divides y organizas en escritorios y ventanas, un worktree y una rama de Git para cada tarea con **⌘N**, y diffs que comentas línea a línea y devuelves al agente.

<a href="https://raw.githubusercontent.com/hebbianai/dure/main/docs/readme/media/workspace-tour.mp4">
  <img src="media/workspace-tour.webp" alt="Dure con Claude Code, Codex, Pi y una shell en seis paneles, con proyectos y sesiones en Spaces" width="880" />
</a>

<sub>**[▶ Mira Spaces en 29 segundos](https://raw.githubusercontent.com/hebbianai/dure/main/docs/readme/media/workspace-tour.mp4)** · Grabación de la aplicación nativa con CLI de agentes reales en un proyecto de ejemplo. La lista de issues de GitHub usa datos de demostración.</sub>

[Spaces y paneles →](https://docs.dureai.dev/en/spaces-and-panes) · [Trabajo en paralelo con worktrees](https://docs.dureai.dev/en/first-parallel-workflow) · [Revisión y comentarios](https://docs.dureai.dev/en/review-and-feedback)

## Agentes compatibles

**Claude Code · Codex · Pi · OpenCode · Gemini CLI · Kimi Code**

Usa las CLI de agentes que ya tienes instaladas y tus cuentas de proveedor actuales. El acceso a modelos, las suscripciones y los cargos de uso siguen siendo responsabilidad de cada proveedor.

Claude Code, Codex, OpenCode, Pi y Antigravity tienen integraciones de chat estructurado cuando el entorno instalado las admite. Las funciones de terminal, historial, reanudación y cuentas varían según el proveedor. [Consulta las capacidades por proveedor →](https://docs.dureai.dev/en/providers)

## Instalación y estado por plataforma

| Plataforma | Disponibilidad actual |
| --- | --- |
| macOS · Apple Silicon | [Descarga oficial](https://www.dureai.dev/download/mac/) |
| Windows | Código disponible; validación nativa de escritorio e instalador público pendientes. |
| Linux · x86_64, arm64 | Beta pública: [descarga](https://www.dureai.dev/download/#linux) el paquete AppImage o Debian, que se actualiza desde la aplicación. [Instalar en Linux](https://docs.dureai.dev/en/install#install-on-linux) · [límites](https://docs.dureai.dev/en/install#linux-beta-limits) |
| iOS | [App Store](https://apps.apple.com/app/id6813029287) (iPhone; se empareja con la app de macOS). |
| Android · ARM64 | [Descargar APK preliminar](https://github.com/hebbianai/hebbian-releases/releases/download/android-v0.2.4/Dure_0.2.4_android_arm64.apk) · Android 7.0 o posterior con Android System WebView actualizado. Probado en emulador; validación en dispositivos físicos pendiente. En la versión 0.1.4, **Reset device** no eliminaba nada: si la usaste, quita ese teléfono en **Configuración → Teléfono → Dispositivos registrados** en cada ordenador emparejado y borra su clave de los servidores que añadiste a mano. |

Para compilar desde el código y consultar la cobertura de verificación, ve a la [guía de desarrollo por plataforma](../../CONTRIBUTING.md#platforms).

### Empieza en tu Mac

1. **[Descarga Dure para macOS](https://www.dureai.dev/download/mac/)** en un Mac con Apple Silicon. Abre la imagen de disco y mueve la app a **Aplicaciones**.
2. Instala al menos una CLI de agente compatible e inicia sesión. Sigue la [guía de instalación](https://docs.dureai.dev/en/install), incluidas las indicaciones de seguridad de macOS.
3. Abre en Dure un proyecto Git que conozcas. Pulsa **⌘N**, empieza con una tarea pequeña y síguela en **Trabajo**.

<details>
<summary>Algunos límites que conviene conocer</summary>

- **Los worktrees separan archivos, no permisos.** No son entornos de aislamiento de seguridad: no aíslan credenciales, procesos ni acceso a la red. Los cambios aún pueden entrar en conflicto al integrarlos.
- **El host debe seguir activo.** Las sesiones gestionadas pueden continuar sin la ventana de la app mientras el proceso host y el equipo sigan en ejecución. Un reinicio termina el proceso original; la recuperación crea otro.
- **La revisión sigue siendo necesaria.** Comprueba los permisos del agente, los cambios y las pruebas antes de aceptar el trabajo. El cambio de cuenta y las sesiones remotas tienen límites según el proveedor y el entorno de ejecución.

[Sesiones y recuperación](https://docs.dureai.dev/en/session-model) · [SSH](https://docs.dureai.dev/en/remote-and-ssh) · [Seguridad del trabajo](https://docs.dureai.dev/en/current-limits)

</details>

### Instalación para desarrollar desde el código

En un Mac con Apple Silicon, instala Git, Xcode Command Line Tools, la [versión fijada de Node](../../.node-version) y [rustup](https://rustup.rs/). Después ejecuta:

```sh
git clone https://github.com/hebbianai/dure.git
cd dure
corepack enable
pnpm install --frozen-lockfile
pnpm app:dev
```

Esto prepara el entorno de ejecución y la CLI e inicia la aplicación de desarrollo. La primera compilación nativa puede tardar. Para ver qué puedes compilar y probar en tu sistema operativo, empieza por la [guía de contribución](../../CONTRIBUTING.md#start-here). Consulta la [guía de instalación para desarrollo](../../CONTRIBUTING.md#development-installation) para instalar la `.app` local, configurar las herramientas y trabajar en Windows/Linux/iOS/Android.

## Alcance del código abierto

Copyright (C) 2026 [Hebbian AI](../../NOTICE).

El código propio de escritorio, móvil, entorno de ejecución (incluido Hmux), CLI y servicios publicado aquí está disponible bajo la [Licencia Apache, versión 2.0 (Apache-2.0)](../../LICENSE); los componentes de terceros conservan sus licencias y avisos. Puedes usar, modificar y redistribuir el código conforme a esas licencias. Al redistribuirlo, debes conservar la licencia, los avisos de copyright y el archivo [NOTICE](../../NOTICE), como exige Apache-2.0. Las versiones publicadas anteriormente bajo MIT o GPL-3.0-only siguen disponibles bajo esos términos.

[TRADEMARK.md](../../TRADEMARK.md) explica el uso del nombre, logotipo e iconos de Dure, y la distinción entre las compilaciones comunitarias y las oficiales de Hebbian AI.

La licencia del código no incluye acceso a los servicios operados. Las claves de firma, las credenciales de despliegue y los registros comerciales y operativos confidenciales permanecen privados.

## Contribuir

Consulta la [guía de contribución](../../CONTRIBUTING.md) y el [código de conducta](../../CODE_OF_CONDUCT.md), o [informa de un error o propone una función](https://github.com/hebbianai/dure/issues/new/choose). Para vulnerabilidades, utiliza el canal privado de la [política de seguridad](../../SECURITY.md). Las guías de contribución y comunidad están disponibles por ahora en inglés.

- **Notas de versión:** [GitHub Releases](https://github.com/hebbianai/dure/releases)
- **Privacidad y datos de uso:** [Privacidad y datos de uso](https://docs.dureai.dev/en/privacy-and-telemetry)
- **Comunidad:** [Discord](https://discord.gg/aTuRV6DXhb)
- **Novedades:** [X · @hebbianai_](https://x.com/hebbianai_)

---

<div align="center">

**Todos tus agentes de IA. Una sola app.**

[Descargar Dure](https://www.dureai.dev/download/mac/) · [Leer la documentación](https://docs.dureai.dev/en/introduction) · [dureai.dev](https://www.dureai.dev/) · [X](https://x.com/hebbianai_) · [Discord](https://discord.gg/aTuRV6DXhb)

</div>
