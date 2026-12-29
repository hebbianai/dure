// What `dure backend remove` reads on the host, and how it reads the answers.
// The script is fixed text and changes nothing there. Where Dure writes comes
// from the modules that write it, so a file one of them adds is read here too.
// What the host prints is data: names are shown, never used as a path or a
// command. Whatever is there and can't be read is an `unread` answer with its
// path, so that a gap is never mistaken for nothing.

import { SERVICE, SERVICE_FOLDER } from "./backend-boot-service.mjs";
import {
  COMMAND_FOLDER, GLOBAL_COMMANDS, HOST_BUSY_EXIT, HOST_LOCK, hostText, INSTALL_CACHE, INSTALL_ROOT,
} from "./backend-install-host.mjs";
import { CHECKPOINT_HOOK_COMMAND, HOOK_PROVIDERS } from "./checkpoint-hook.mjs";
import { LINGERING_STATE } from "./host-lingering.mjs";
import { staysWithoutBackend } from "./installed-releases.mjs";
import { SETTINGS_COPY } from "./kept-settings-copy.mjs";
import { globalIntegrationPaths } from "./orchestration-integration-target.mjs";
import { CONTROL_EXTENSION_LOCATIONS, LIFECYCLE_EXTENSION_LOCATIONS } from "./provider-lifecycle-extensions.mjs";

/** What the Dure app calls its data folder. */
export const APP_DATA_FOLDER = "io.hebbian.ade";
/** Beside the backend's data: says that a removal told the backend to stop. */
export const REMOVAL_RECORD = "removal.json";
const INTEGRATIONS = globalIntegrationPaths();
/** The provider settings files that can hold Dure's entries, in the home. */
const SETTINGS = [
  ...new Set([
    ...INTEGRATIONS.flatMap(({ settings }) => settings),
    ...HOOK_PROVIDERS.map(({ directory, file }) => `${directory}/${file}`),
  ]),
];
/** The same files in an account's own folder, which holds them by name. */
const ACCOUNT_SETTINGS = [...new Set(SETTINGS.map((path) => path.split("/").at(-1)))];
/** The folders in the home that hold only Dure's provider integration files. */
const FOLDERS = [...INTEGRATIONS.flatMap(({ folders }) => folders),
  ...CONTROL_EXTENSION_LOCATIONS.map((location) => `.dure/${location}`)];

/** Goes on only with a `$name` that ends in a dot and eight hexadecimal digits,
 * as a release that was taken out of use has. */
const EIGHT_DIGITS = 'case "${name##*.}" in *[!0-9a-f]*|"") continue;; ????????) ;; *) continue;; esac';

/** A path as the report shows it. */
export const inHome = (path) => path.replace("$HOME", "~");

/** Read-only facts as `key=value` lines; a key can come more than once. `root`
 * is the program files' folder behind any link, which the installer's own
 * links name. `closed` says that a folder, or one on the way to it, is there
 * and can't be read. A settings file counts when it mentions the program
 * files, Dure's inbox tools or a hook an older CLI added. Any name is printed
 * as it is, with printf, as some shells' echo turns `\n` in one into a line of
 * the script's own; one that holds a line break is told of instead. */
export const HOST_REMOVE_FACTS_SCRIPT = `# dure-backend-remove facts
newline='
'
listed="${INSTALL_ROOT}"
root=$(cd "$listed" 2>/dev/null && pwd -P) || root=
real=\${root:-$listed}
unread() { printf 'unread=%s\\n' "$1"; }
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
  unread "${inHome(INSTALL_ROOT)}"
else
  for entry in "$listed"/versions/*; do
    present "$entry" || continue
    name=\${entry##*/}
    case "$name" in *"$newline"*) echo unknownRelease=unnamed; continue;; esac
    if [ -d "$entry" ] && { ! folder "$entry" || closed "$entry/bin"; }; then
      unread "${inHome(INSTALL_ROOT)}/versions/$name"
      continue
    fi
    kind=release
    case "$name" in *[!A-Za-z0-9._+@-]*) kind=unknown;; esac
    [ ! -L "$entry" ] && [ -O "$entry" ] && [ -f "$entry/bin/dure.mjs" ] || kind=unknown
    if [ $kind = release ]; then
      printf 'release=%s %s\\n' "$(kib "$entry")" "$name"
    else
      printf 'unknownRelease=%s\\n' "$name"
    fi
  done
fi
# Releases out of their place: ".gone." is only to be deleted, ".aside." is whole
# and can go back, and ".remove." may be half deleted. Of these two only a
# release that works can say what still uses them.
for entry in "$listed"/.gone.* "$listed"/.aside.* "$listed"/.remove.*; do
  [ -d "$entry" ] && [ ! -L "$entry" ] && [ -O "$entry" ] || continue
  name=\${entry##*/.}
  kind=\${name%%.*}
  name=\${name#*.}
  ${EIGHT_DIGITS}
  case "$name" in *[!A-Za-z0-9._+-]*) continue;; esac
  printf '%s=%s %s\\n' "$kind" "$(kib "$entry")" "\${name%.*}"
done
if present "$listed/current"; then
  inUse=$(readlink "$listed/current")
  [ -x "$listed/current/bin/dure" ] && echo current=works || printf 'current=%s\\n' "\${inUse##*/}"
fi
record="$HOME/.dure/backend/${REMOVAL_RECORD}"
if [ -r "$record" ]; then
  descriptor="$HOME/.dure/backend/control-plane.json"
  stamp=$(stat -c '%i:%Z' "$descriptor" 2>/dev/null || stat -f '%i:%c' "$descriptor" 2>/dev/null)
  told=$(sed -n 's/^{"schemaVersion":1,"generation":"\\(local-v1-[0-9a-f]*\\)","descriptor":"\\([0-9:]*\\)","stopped":\\([a-z]*\\)}$/\\1 \\2 \\3/p' "$record")
  ended() {
    [ ! -x "$listed/current/bin/dure-control-plane" ] ||
      "$listed/current/bin/dure-control-plane" await-generation-stopped --home "$HOME/.dure" --generation "$1" --timeout-ms 0 </dev/null >/dev/null 2>&1
  }
  case "$told" in
    *" $stamp true") ended "\${told%% *}" && echo "removal=stopped \${told%% *}";;
    *" $stamp false") ended "\${told%% *}" || echo "removal=waits \${told%% *}";;
  esac
fi
# Dure deletes nothing behind a link, so one on the way is told at once.
ways() {
  way=\${1%/*}
  while [ "$way" != "$HOME" ] && [ -n "$way" ]; do
    [ -L "$way" ] && printf 'linked=~%s\\n' "\${way#"$HOME"}"
    way=\${way%/*}
  done
}
present "$listed" && ways "$listed/versions"
for path in "$HOME/.dure/backend/" "$HOME/.dure/runtimes/claude-code" "${SERVICE_FOLDER}/${SERVICE}" "$HOME/.cache/dure/cli-verification"; do
  present "$path" && ways "$path"
done
for name in ${GLOBAL_COMMANDS.join(" ")}; do [ -L "${COMMAND_FOLDER}/$name" ] && ways "${COMMAND_FOLDER}/$name"; done
closed "${COMMAND_FOLDER}" && unread "${inHome(COMMAND_FOLDER)}"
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
closed "${SERVICE_FOLDER}" && unread "${inHome(SERVICE_FOLDER)}"
present "${SERVICE_FOLDER}/${SERVICE}" && echo service=present
present "${SERVICE_FOLDER}/${SERVICE}.d" && echo serviceDropIn=present
command -v loginctl >/dev/null 2>&1 && ${LINGERING_STATE} 2>/dev/null
closed "$HOME/.cache" && unread "~/.cache"
for entry in "${INSTALL_CACHE}"* "$HOME/.cache/dure/cli-verification"; do
  present "$entry" && echo cache=present
done
if closed "$HOME/.dure"; then
  unread "~/.dure"
else
  for path in runtimes skills/receipts accounts; do
    closed "$HOME/.dure/$path" && unread "~/.dure/$path"
  done
fi
folder "$HOME/.dure/runtimes/claude-code" && printf 'chatRuntimeKiB=%s\\n' "$(kib "$HOME/.dure/runtimes/claude-code")"
folder "$HOME/.dure" && printf 'dataKiB=%s\\n' "$(kib "$HOME/.dure")"
present "$HOME/.dure/skills/receipts" && echo skills=present
closed "$HOME/.local/share" && unread "~/.local/share"
present "$HOME/.local/share/${APP_DATA_FOLDER}" && echo "app=~/.local/share/${APP_DATA_FOLDER}"
if [ -n "\${XDG_DATA_HOME:-}" ]; then
  if present "$XDG_DATA_HOME" && ! folder "$XDG_DATA_HOME"; then
    unread '$XDG_DATA_HOME'
  elif present "$XDG_DATA_HOME/${APP_DATA_FOLDER}"; then
    printf 'app=%s/${APP_DATA_FOLDER}\\n' "$XDG_DATA_HOME"
  fi
fi
mentions() {
  if closed "\${1%/*}"; then unread "$2"; return; fi
  present "$1" || return 0
  if [ ! -f "$1" ] || [ ! -r "$1" ]; then unread "$2"; return; fi
  grep -qF -e "$listed/" -e "$real/" -e dure-orchestration -e /dure/orchestration/ -e "${CHECKPOINT_HOOK_COMMAND}" "$1" 2>/dev/null
  case $? in 0) printf 'settings=%s\\n' "$2";; 1) ;; *) unread "$2";; esac
}
owned() {
  if closed "\${1%/*}"; then unread "\${2%/*}"; elif present "$1"; then printf 'folder=%s\\n' "$2"; ways "$1"; fi
}
for file in ${SETTINGS.join(" ")}; do mentions "$HOME/$file" "~/$file"; done
for path in ${FOLDERS.join(" ")}; do owned "$HOME/$path" "~/$path"; done
# Match lastChannel on the computer doing the removal, including hidden entries.
shared='${LIFECYCLE_EXTENSION_LOCATIONS.join(" ")}'
for channels in "$listed/channels" "$HOME/.dure/channels"; do
  if closed "$channels"; then unread "~\${channels#"$HOME"}"; shared=; break; fi
  for entry in "$channels"/* "$channels"/.[!.]* "$channels"/..?*; do
    if present "$entry"; then shared=; break; fi
  done
done
for path in $shared; do owned "$HOME/$path" "~/$path"; done
for copy in "$HOME/.codex/config.toml${SETTINGS_COPY}"*; do
  present "$copy" || continue
  case "$copy" in *"$newline"*) ;; *) printf 'settingsCopy=~/.codex/%s\\n' "\${copy##*/}";; esac
done
for account in "$HOME"/.dure/accounts/*; do
  [ -d "$account" ] || continue
  name=\${account##*/}
  case "$name" in *"$newline"*) unread "an account in ~/.dure/accounts with a line break in its name"; continue;; esac
  for file in ${ACCOUNT_SETTINGS.join(" ")}; do mentions "$account/$file" "~/.dure/accounts/$name/$file"; done
  for path in $shared; do owned "$account/$path" "~/.dure/accounts/$name/$path"; done
done
echo read=all
`;

/** Before the list, as a server can print a greeting first. */
const LISTING = "releases=";
/** The releases there, as the release in use there lists them: the module that
 * removes them says what it would keep. One that can't remove itself, from
 * before it could, says "absent". */
export const HOST_RELEASES_SCRIPT = `# dure-backend-remove releases
release="${INSTALL_ROOT}/current/bin"
[ -f "$release/lib/backend-remove-here.mjs" ] || { echo "${LISTING}absent"; exit 0; }
printf %s "${LISTING}"
"$release/dure" backend releases --json </dev/null 2>/dev/null
exit 0
`;

/** Takes the install's lock, so that no computer installs meanwhile. */
const LOCKED = `mkdir -p "$HOME/.cache" && exec 9>"${HOST_LOCK}" || exit 1
flock -n -E ${HOST_BUSY_EXIT} 9 || exit $?`;

/** The removal itself, by the release in use there. One that was cut off while
 * that release was out of its place gets it back first: \`current\` still names
 * it. */
export const hostRemoveScript = (generation, stops) => `# dure-backend-remove run
${LOCKED}
root="${INSTALL_ROOT}"
inUse=$(readlink "$root/current")
inUse=\${inUse##*/}
if [ -n "$inUse" ] && [ ! -e "$root/versions/$inUse" ]; then
  for entry in "$root/.aside.$inUse".*; do
    name=$entry
    ${EIGHT_DIGITS}
    [ "\${entry%.*}" = "$root/.aside.$inUse" ] && [ -d "$entry" ] && [ ! -L "$entry" ] && [ -O "$entry" ] || continue
    mv "$entry" "$root/versions/$inUse" && break
  done
fi
"$root/current/bin/dure" backend remove-here --generation ${generation} --stops ${stops} </dev/null 2>/dev/null
status=$?
[ $status -eq 0 ] && rm -f "${HOST_LOCK}"
exit $status
`;

/** Finishes a removal that was cut off in its very last step, when the release
 * that did the work is gone: the folders it had found unused and marked to be
 * deleted, by their exact names, and what the install put beside the releases.
 * Any other folder stays, as nothing there can say what uses it any more. */
export const HOST_LEFTOVERS_SCRIPT = `# dure-backend-remove leftovers
${LOCKED}
root="${INSTALL_ROOT}"
record="$HOME/.dure/backend/${REMOVAL_RECORD}"
grep -q '"stopped":true}$' "$record" || exit 1
# Cut off after its last folder, or deleted by hand since: nothing is left.
[ -e "$root" ] || [ -L "$root" ] || { rm -f "$record" "${HOST_LOCK}"; exit 0; }
[ ! -L "$root" ] && [ -O "$root" ] && cd "$root" && [ ! -x current/bin/dure ] || exit 1
status=0
for entry in .gone.*; do
  [ -d "$entry" ] && [ ! -L "$entry" ] && [ -O "$entry" ] || continue
  name=\${entry#.gone.}
  ${EIGHT_DIGITS}
  case "$name" in *[!A-Za-z0-9._+-]*) continue;; esac
  chmod -R u+rwX "./$entry" 2>/dev/null
  rm -rf "./$entry" || { status=1; printf 'left=%s\\n' "$entry"; }
done
[ $status -eq 0 ] || exit $status
rm -f current
for file in bin/dure launcher/dure.mjs .mutation-lock/owner-*.json; do
  [ -d "\${file%/*}" ] && [ ! -L "\${file%/*}" ] && rm -f "$file"
done
rmdir bin launcher versions .mutation-lock 2>/dev/null
cd "$HOME" && rmdir "$root" 2>/dev/null
rm -f "$record" "${HOST_LOCK}"
`;

const sized = ({ id, bytes }) => ({ name: hostText(id), bytes: Number.isSafeInteger(bytes) ? bytes : null });

/** One entry of the list as the module writes it: `id`, `uses` and, for a
 * release, `changed`. Throws for any other shape, since what is missing could
 * be what keeps it. */
function listedRelease({ id, bytes, uses, changed }) {
  if (typeof id !== "string" || !Array.isArray(uses)) throw new Error("not a release");
  const kept = uses.map(({ use, by }) => {
    const names = (value) => typeof value === "string" || typeof value === "number";
    if (typeof use !== "string" || !Array.isArray(by) || !by.every(names)) throw new Error("not a use");
    return { use: hostText(use), by: by.map((name) => hostText(String(name))) };
  });
  return { ...sized({ id, bytes }), uses: kept, stays: staysWithoutBackend({ uses: kept, changed }) };
}

/**
 * What goes and what stays of the releases there when the backend is removed:
 * `{ releases, leftovers, keptReleases, unknownReleases }`. Null for a server
 * whose release can't tell, from before it could, and `{ unread }`, what it
 * said, when it couldn't say what uses them.
 */
export function parseInstalledReleases(stdout) {
  const text = stdout.toString("utf8").split("\n").findLast((line) => line.startsWith(LISTING))?.slice(LISTING.length);
  if (text === "absent") return null;
  let listed;
  try {
    listed = JSON.parse(text);
    if (listed.kind !== "dure.releases") return { unread: hostText(listed.error?.message) ?? NOT_LISTED };
    if (!Array.isArray(listed.unrecognized)) throw new Error("not the list");
    const releases = listed.releases.map(listedRelease);
    // The first releases with a list didn't say these yet.
    if (!listed.leftovers || listed.releases.some(({ changed }) => typeof changed !== "boolean")) return null;
    const leftovers = listed.leftovers.map(listedRelease);
    // Set aside by a cleanup, but whole. The releases before it was done so
    // didn't list any.
    const whole = [...releases, ...(listed.waiting ?? []).map(listedRelease)];
    const goes = ({ stays }) => stays === null;
    return {
      releases: whole.filter(goes).map(({ name, bytes, uses }) => ({
        name,
        bytes,
        /** How many programs run from it now; one that still does then keeps it. */
        processes: uses.find(({ use }) => use === "process")?.by.length ?? 0,
      })),
      leftovers: leftovers.filter(goes).map(({ name, bytes }) => ({ name, bytes })),
      keptReleases: [...whole, ...leftovers]
        .filter((release) => !goes(release))
        .map(({ name, bytes, stays }) => ({ name, bytes, ...stays })),
      unknownReleases: listed.unrecognized.map((name) => hostText(String(name))),
    };
  } catch {
    return { unread: NOT_LISTED };
  }
}

const NOT_LISTED = "the installed releases";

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
  const named = (value) => {
    const [first, name] = value.split(" ");
    return name === undefined ? { name: first, bytes: null } : { name, bytes: bytesOf(first) };
  };
  const chatRuntimeBytes = bytesOf(one("chatRuntimeKiB"));
  const dataBytes = bytesOf(one("dataKiB"));
  return {
    system: one("system"),
    home: one("home"),
    // A size the host couldn't give leaves the name alone on its line.
    releases: all("release").map(named),
    /** Releases out of their place: ones that are only to be deleted, whole ones
     * that can go back, and what a deletion left that was cut. Something may
     * still use the last two. */
    deleting: all("gone").map(named),
    aside: all("aside").map(named),
    leftovers: all("remove").map(named),
    /** The backend that a removal told to stop and no other has followed, by its
     * generation, and whether it did stop. */
    removal: one("removal") && { stopped: one("removal").startsWith("stopped "), generation: one("removal").split(" ")[1] },
    /** Folders on the way to Dure's files that are links. */
    linked: [...new Set(all("linked"))],
    unknownReleases: all("unknownRelease"),
    /** Whether a release is in use there: "works", the name of one that isn't in
     * its place, or null. */
    current: one("current"),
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
    settingsCopies: all("settingsCopy"),
    skills: one("skills") === "present",
    cache: one("cache") === "present",
    lingering: one("Linger") === "yes",
    // The app's own data folder, which is there while the app isn't running.
    app: one("app"),
    unread: [...new Set(all("unread"))],
  };
}
