// What `dure backend remove` reads on the host, and how it reads the answers.
// The script is fixed text and changes nothing there. Where Dure writes comes
// from the modules that write it, so a file one of them adds is read here too.
// What the host prints is data: names are shown, never used as a path or a
// command. Whatever is there and can't be read is an `unread` answer with its
// path, so that a gap is never mistaken for nothing.

import { SERVICE, SERVICE_FOLDER } from "./backend-boot-service.mjs";
import { COMMAND_FOLDER, GLOBAL_COMMANDS, hostText, INSTALL_ROOT } from "./backend-install-host.mjs";
import { globalIntegrationPaths } from "./orchestration-integration-target.mjs";
import { LIFECYCLE_EXTENSION_LOCATIONS } from "./provider-lifecycle-extensions.mjs";
import { CHECKPOINT_HOOK_COMMAND } from "./checkpoint-hook.mjs";

/** What a name in a list may hold. Another one is told of, not printed: a line
 * break in it would read as a line of the script's own. */
const ODD_NAME = "*[!A-Za-z0-9._+@-]*";

const INTEGRATIONS = globalIntegrationPaths();
/** The provider settings files that can hold Dure's entries, in the home. */
const SETTINGS = [...new Set(INTEGRATIONS.flatMap(({ settings }) => settings))];
/** The same files in an account's own folder, which holds them by name. */
const ACCOUNT_SETTINGS = [...new Set(SETTINGS.map((path) => path.split("/").at(-1)))];
/** The folders in providers' homes that hold only Dure's files. */
const FOLDERS = [...INTEGRATIONS.flatMap(({ folders }) => folders), ...LIFECYCLE_EXTENSION_LOCATIONS];

/** Read-only facts as `key=value` lines; a key can come more than once. `root`
 * is the program files' folder behind any link, which the installer's own
 * links name. A settings file counts when it mentions that folder, Dure's
 * inbox tools or a hook an older CLI added. `closed` says that a folder, or
 * one on the way to it, is there and can't be read. */
export const HOST_REMOVE_FACTS_SCRIPT = `# dure-backend-remove facts
listed="${INSTALL_ROOT}"
root=$(cd "$listed" 2>/dev/null && pwd -P) || root=
real=\${root:-$listed}
unread() { echo "unread=$1"; }
present() { [ -e "$1" ] || [ -L "$1" ]; }
folder() { [ -d "$1" ] && [ -r "$1" ] && [ -x "$1" ]; }
closed() {
  [ "$1" = "$HOME" ] && { ! folder "$HOME"; return; }
  way=$HOME
  rest=\${1#"$HOME"/}
  while :; do
    way="$way/\${rest%%/*}"
    present "$way" && ! folder "$way" && return 0
    case "$rest" in */*) rest=\${rest#*/};; *) return 1;; esac
  done
}
kib() { size=$(du -sk "$1/." 2>/dev/null) && echo "\${size%%[!0-9]*}"; }
printf 'system=%s\\n' "$(uname -s)"
printf 'home=%s\\n' "$HOME"
closed "$HOME" && unread "~"
if closed "$listed" || closed "$listed/versions" || [ -L "$listed/versions" ]; then
  unread "${INSTALL_ROOT.replace("$HOME", "~")}"
else
  for entry in "$listed"/versions/*; do
    present "$entry" || continue
    name=\${entry##*/}
    case "$name" in ${ODD_NAME}) echo unknownRelease=unnamed; continue;; esac
    if folder "$entry" && [ ! -L "$entry" ] && [ -O "$entry" ] && [ -f "$entry/bin/dure.mjs" ]; then
      printf 'release=%s %s\\n' "$(kib "$entry")" "$name"
    else
      printf 'unknownRelease=%s\\n' "$name"
    fi
  done
fi
closed "${COMMAND_FOLDER}" && unread "${COMMAND_FOLDER.replace("$HOME", "~")}"
for name in ${GLOBAL_COMMANDS.join(" ")}; do
  path="${COMMAND_FOLDER}/$name"
  if [ -L "$path" ]; then
    case "$(readlink "$path")" in
      "$listed"/*|"$real"/*) echo "command=$name";;
      *) echo "otherCommand=$name";;
    esac
  elif [ -e "$path" ]; then
    echo "otherCommand=$name"
  fi
done
closed "${SERVICE_FOLDER}" && unread "${SERVICE_FOLDER.replace("$HOME", "~")}"
present "${SERVICE_FOLDER}/${SERVICE}" && echo service=present
present "${SERVICE_FOLDER}/${SERVICE}.d" && echo serviceDropIn=present
closed "$HOME/.dure" && unread "~/.dure"
folder "$HOME/.dure/runtimes" && printf 'chatRuntimeKiB=%s\\n' "$(kib "$HOME/.dure/runtimes")"
folder "$HOME/.dure" && printf 'dataKiB=%s\\n' "$(kib "$HOME/.dure")"
present "$HOME/.dure/skills/receipts" && echo skills=present
closed "$HOME/.local/share" && unread "~/.local/share"
if [ -n "\${XDG_DATA_HOME:-}" ] && present "$XDG_DATA_HOME" && ! folder "$XDG_DATA_HOME"; then
  unread XDG_DATA_HOME
fi
for data in "$HOME/.local/share" "\${XDG_DATA_HOME:-}"; do
  [ -n "$data" ] && present "$data/io.hebbian.ade" && echo app=present
done
mentions() {
  if closed "\${1%/*}"; then unread "$2"; return; fi
  present "$1" || return 0
  if [ ! -f "$1" ] || [ ! -r "$1" ]; then unread "$2"; return; fi
  grep -qF -e "$listed/" -e "$real/" -e dure-orchestration -e /dure/orchestration/ -e "${CHECKPOINT_HOOK_COMMAND}" "$1" 2>/dev/null
  case $? in 0) printf 'settings=%s\\n' "$2";; 1) ;; *) unread "$2";; esac
}
for file in ${SETTINGS.join(" ")}; do mentions "$HOME/$file" "~/$file"; done
closed "$HOME/.dure/accounts" && unread "~/.dure/accounts"
for account in "$HOME"/.dure/accounts/*; do
  [ -d "$account" ] || continue
  name=\${account##*/}
  case "$name" in ${ODD_NAME}) unread "an account in ~/.dure/accounts with an unusual name"; continue;; esac
  for file in ${ACCOUNT_SETTINGS.join(" ")}; do mentions "$account/$file" "~/.dure/accounts/$name/$file"; done
done
for path in ${FOLDERS.join(" ")}; do
  if closed "$HOME/\${path%/*}"; then unread "~/\${path%/*}"; elif present "$HOME/$path"; then echo "folder=~/$path"; fi
done
echo read=all
`;

const KIB = /^\d{1,12}$/;
const bytesOf = (kib) => (KIB.test(kib ?? "") ? Number(kib) * 1024 : null);

/**
 * The script's answers, or null when it was cut short: what is missing then
 * can't be told from what isn't there. Sizes are bytes, or null where the host
 * didn't say. `unread` names each path that is there and couldn't be read.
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
    // A size the host couldn't give leaves the name alone on its line.
    releases: all("release").map((value) => {
      const [first, name] = value.split(" ");
      return name === undefined ? { name: first, bytes: null } : { name, bytes: bytesOf(first) };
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
    folders: all("folder"),
    skills: one("skills") === "present",
    app: one("app") === "present",
    unread: [...new Set(all("unread"))],
  };
}
