// What `dure backend remove` reads on the host, and how it reads the answers.
// The script is fixed text and changes nothing there. What the host prints is
// data: names are shown, never used as a path or a command.

import { hostText } from "./backend-install-host.mjs";

/** What a name in a list may hold. Another one is counted, not printed: a
 * line break in it would read as a line of the script's own. */
const ODD_NAME = "*[!A-Za-z0-9._+@-]*";

/** The global commands `dure install --global` links into its own folder. */
const COMMANDS = "dure dure-control-plane hebbian-ade hebbian-ide";

/** Read-only facts as `key=value` lines. A key can come more than once.
 * `settings` names each provider settings file that mentions Dure's program
 * files or its inbox tools, which `dure integration` writes there, each
 * account's own copy included. */
export const HOST_REMOVE_FACTS_SCRIPT = `# dure-backend-remove facts
root="$HOME/.local/share/hebbian-ide-cli"
units="$HOME/.config/systemd/user"
kib() { du -sk "$1" 2>/dev/null | awk 'NR == 1 { print $1 }'; }
printf 'system=%s\\n' "$(uname -s)"
printf 'home=%s\\n' "$HOME"
for entry in "$root"/versions/*; do
  [ -e "$entry" ] || [ -L "$entry" ] || continue
  name=\${entry##*/}
  case "$name" in ${ODD_NAME}) echo unknownRelease=unnamed; continue;; esac
  if [ -d "$entry" ] && [ ! -L "$entry" ] && [ -O "$entry" ] && [ -f "$entry/bin/dure.mjs" ]; then
    printf 'release=%s %s\\n' "$(kib "$entry")" "$name"
  else
    printf 'unknownRelease=%s\\n' "$name"
  fi
done
for name in ${COMMANDS}; do
  path="$HOME/.local/bin/$name"
  if [ -L "$path" ]; then
    case "$(readlink "$path")" in "$root"/*) echo "command=$name";; *) echo "otherCommand=$name";; esac
  elif [ -e "$path" ]; then
    echo "otherCommand=$name"
  fi
done
[ -f "$units/dure-backend.service" ] && echo service=present
[ -d "$units/dure-backend.service.d" ] && echo serviceDropIn=present
[ -d "$HOME/.dure/runtimes" ] && printf 'chatRuntimeKiB=%s\\n' "$(kib "$HOME/.dure/runtimes")"
[ -d "$HOME/.dure" ] && printf 'dataKiB=%s\\n' "$(kib "$HOME/.dure")"
[ -d "\${XDG_DATA_HOME:-$HOME/.local/share}/io.hebbian.ade" ] && echo app=present
mentions() {
  [ -f "$1" ] && grep -qF -e "$root/" -e dure-orchestration "$1" 2>/dev/null && printf 'settings=%s\\n' "$2"
}
mentions "$HOME/.claude.json" "~/.claude.json"
mentions "$HOME/.claude/settings.json" "~/.claude/settings.json"
mentions "$HOME/.codex/config.toml" "~/.codex/config.toml"
for account in "$HOME"/.dure/accounts/*; do
  name=\${account##*/}
  case "$name" in ${ODD_NAME}) [ -d "$account" ] && echo unreadSettings=unnamed; continue;; esac
  for file in .claude.json settings.json config.toml; do
    mentions "$account/$file" "~/.dure/accounts/$name/$file"
  done
done
echo read=all
`;

const KIB = /^\d{1,12}$/;
const bytesOf = (kib) => (KIB.test(kib ?? "") ? Number(kib) * 1024 : null);

/**
 * The script's answers, or null when it was cut short: what is missing then
 * can't be told from what isn't there. Sizes are bytes, or null where the host
 * didn't say.
 */
export function parseRemoveFacts(stdout) {
  const values = new Map();
  for (const line of stdout.toString("utf8").split("\n")) {
    const separator = line.indexOf("=");
    if (separator <= 0) continue;
    const key = line.slice(0, separator);
    values.set(key, [...(values.get(key) ?? []), hostText(line.slice(separator + 1))]);
  }
  const all = (key) => values.get(key) ?? [];
  const one = (key) => all(key)[0] ?? null;
  if (one("read") !== "all" || !one("home")?.startsWith("/")) return null;
  const chatRuntimeBytes = bytesOf(one("chatRuntimeKiB"));
  const dataBytes = bytesOf(one("dataKiB"));
  return {
    system: one("system"),
    home: one("home"),
    releases: all("release").map((value) => {
      const [kib, ...name] = value.split(" ");
      return name.length === 0
        ? { name: kib, bytes: null }
        : { name: name.join(" "), bytes: bytesOf(kib) };
    }),
    unknownReleases: all("unknownRelease"),
    commands: all("command"),
    otherCommands: all("otherCommand"),
    service: one("service") === "present",
    serviceDropIn: one("serviceDropIn") === "present",
    chatRuntime: one("chatRuntimeKiB") === null ? null : { bytes: chatRuntimeBytes },
    // The folder that stays, without the chat runtime inside it, which goes.
    data:
      one("dataKiB") === null
        ? null
        : { bytes: dataBytes === null ? null : Math.max(0, dataBytes - (chatRuntimeBytes ?? 0)) },
    settings: all("settings"),
    unreadSettings: all("unreadSettings").length > 0,
    app: one("app") === "present",
  };
}
