// The systemd user service that starts a Linux host's backend when the host
// boots: its unit, the script that sets it up, and what the host's answers
// mean. `dure backend install` runs the script once the backend is installed.
//
// The service and the install both ask `dure backend activate` again while the
// backend is recovering. The service does so within the start that the install
// checks, just as at boot. Only activate starts or replaces a backend.
// The service joins a running backend, so setting the service up moves no
// backend and no agent. The backend it starts at boot and each agent move
// into scopes of their own as they start
// (hmux-local-platform's user_scope), which a shutdown stops with SIGTERM
// first, so limits set with `systemctl --user edit` bind only what stays in the
// service: a backend of an older release, or one systemd gives no scope. That
// decides these lines of the unit:
// - KillMode=process: stopping or restarting the service must not end agents.
// - OOMPolicy=continue: one build that runs out of memory must not count as a
//   failure of the service, which would activate again.
// - ConditionPathExists: systemd ends every user service at the user's last
//   logout, unless the user may linger. The service starts only then.
// - TasksMax: a service gets fewer tasks than a login session by default, and
//   agents run builds.
// - Restart: a slow boot can outlast even the retries within one start.

import {
  DEFINE_ENABLE_LINGERING,
  KEEP_LINGERING_RECORD,
  LINGERING_FIX_COMMAND,
  LINGERING_STATE,
} from "./host-lingering.mjs";

export const SERVICE = "dure-backend.service";
/** Where the user's services lie, as the host's shell expands it. */
export const SERVICE_FOLDER = "$HOME/.config/systemd/user";

/**
 * What the install and the service both run, in the user's login shell (`-lc`).
 * The backend passes its environment on to agents, and their keys and proxy are
 * often set in shell files, so an update and a reboot must read the same ones.
 */
const ACTIVATE_COMMAND = "exec ~/.local/bin/dure backend activate";
const ACTIVATE_REST_SECONDS = 3;

/** A staged backend can still be migrating its store when activate gives up
 * (#1751). Ask again in /bin/sh, passing only the command to the login shell.
 * Keep the final answer and leave its status for the caller. `within` allows a
 * further try only in the first so many seconds. */
export function activateLoop({ shell, tries, within, args = "", closeLock = false }) {
  const unlock = closeLock ? " 9>&-" : "";
  // backend-reconcile writes compact JSON, or a line that begins with the code.
  // A login profile can print before either. Each ? matches a JSON quote
  // without a backslash or a single quote, neither of which can travel in the
  // install's SSH command.
  const recovering = args.includes("--json")
    ? '*"error":{"code":"recovering"[,}]*'.replaceAll('"', "?")
    : "*recovering:*";
  // The uptime, unlike the date, doesn't jump while a computer boots.
  const uptime = 'uptime() { read -r up _ </proc/uptime; echo "${up%%.*}"; }';
  return [
    ...(within ? [uptime, "began=$(uptime)"] : []),
    "tries=0",
    "while :; do tries=$((tries + 1))",
    "status=0",
    `answer=$(${shell} -lc "${ACTIVATE_COMMAND}${args}" </dev/null 2>&1${unlock}) || status=$?`,
    `[ "$status" -ne 0 ] && [ "$tries" -lt ${tries} ] || break`,
    ...(within ? [`[ $(($(uptime) - began)) -lt ${within} ] || break`] : []),
    `case "$answer" in ${recovering}) sleep ${ACTIVATE_REST_SECONDS}${unlock};; *) break;; esac`,
    "done",
    'printf %s "$answer"',
    "echo",
  ].join("; ");
}

// Activate ends by itself: up to 15 s until the backend is ready and 15 s until
// it has taken over, each with a last answer of 3 s, so about 40 s with the login
// shell. The last try begins 73 s after the first at the latest and is over
// before TimeoutStartSec, which would leave it running (KillMode=process).
const start = activateLoop({ shell: '"$0"', tries: 3, within: 70 }) + '; exit "$status"';

// The script has no single quotes. systemd unescapes it before sh reads it.
// Pass %s as $0 so the login shell's path never becomes shell source.
const execStart = `/bin/sh -c '${start.replace(/[$%\\]/g, "$&$&")}' %s`;

const UNIT = `# Written by dure backend install each time it runs. Change it with
# systemctl --user edit dure-backend, which keeps your changes apart.
[Unit]
Description=Dure backend
ConditionPathExists=/var/lib/systemd/linger/%u
StartLimitIntervalSec=10min
StartLimitBurst=5

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=${execStart}
KillMode=process
OOMPolicy=continue
Restart=on-failure
RestartSec=30
TimeoutStartSec=2min
TasksMax=infinity

[Install]
WantedBy=default.target`;

/**
 * Sets the service up for the next boot and runs it once, which shows that it
 * works. The `key=value` lines say how the host stands, and anything else
 * printed says why. A service its user disabled stays disabled, and lingering is
 * only asked for an enabled one. It comes before the first `systemctl --user`
 * because it starts the user's systemd on a host where no login has; an SSH
 * command without a login session also has no runtime directory set, which only
 * these calls may see.
 */
export const BOOT_SERVICE_SCRIPT = `units="${SERVICE_FOLDER}"
enabled="$units/default.target.wants/${SERVICE}"
user_systemctl() {
  XDG_RUNTIME_DIR="\${XDG_RUNTIME_DIR:-/run/user/$(id -u)}" systemctl --user "$@" </dev/null
}
system=$(systemctl is-system-running </dev/null 2>/dev/null)
echo "system=$system"
if [ "\${system:-offline}" != offline ]; then
  mkdir -p "$units/default.target.wants"
  [ -e "$units/${SERVICE}" ] || ln -sfn ../${SERVICE} "$enabled"
  cat > "$units/${SERVICE}" <<'UNIT'
${UNIT}
UNIT
  ${DEFINE_ENABLE_LINGERING}  [ -L "$enabled" ] && enable_lingering
  ${KEEP_LINGERING_RECORD}
  ${LINGERING_STATE}
  tries=0
  until user_systemctl daemon-reload 2>/dev/null || [ "$tries" -ge 10 ]; do
    tries=$((tries + 1))
    sleep 1
  done
  user_systemctl reset-failed ${SERVICE} 2>/dev/null
  user_systemctl restart ${SERVICE}
  user_systemctl show ${SERVICE} --property=UnitFileState --property=ActiveState
fi 2>&1
`;

const OBSTACLES = Object.freeze({
  no_systemd: {
    fixCommand: "dure backend activate",
    guidance: "That host does not run systemd. Run dure backend activate there after each restart.",
  },
  not_written: {
    guidance: "Its dure-backend service could not be written to ~/.config/systemd/user there.",
  },
  disabled: {
    fixCommand: "systemctl --user enable dure-backend",
    guidance: "Its dure-backend service is not enabled. Run systemctl --user enable dure-backend there.",
  },
  lingering_off: {
    fixCommand: LINGERING_FIX_COMMAND,
    guidance: `That host runs this user's services only during a login. Run ${LINGERING_FIX_COMMAND} there once; the service is already set up.`,
  },
  not_started: {
    fixCommand: "systemctl --user status dure-backend",
    guidance: "Its dure-backend service did not start. Run systemctl --user status dure-backend there to see why.",
  },
});

/** The first thing in the way. The user's systemd states no `UnitFileState` when
 * it does not run, which lingering or the failed start then explains. */
function obstacle({ system, UnitFileState, Linger, ActiveState }) {
  if (!system || system === "offline") return "no_systemd";
  if (UnitFileState === "") return "not_written";
  if (UnitFileState !== undefined && UnitFileState !== "enabled") return "disabled";
  if (Linger !== "yes") return "lingering_off";
  return ActiveState === "active" ? null : "not_started";
}

export const BOOT_SERVICE_ID = "start-at-boot";

/**
 * Whether the host starts its backend when it boots, in `dure doctor`'s
 * dependency shape. `facts` are the script's `key=value` lines and `said` is
 * what the host printed besides them.
 */
export function bootServiceDependency(facts, said) {
  const state = obstacle(facts);
  const entry = { id: BOOT_SERVICE_ID, label: "start when the host boots" };
  if (state === null) return { ...entry, ok: true, state: "enabled" };
  const { fixCommand, guidance } = OBSTACLES[state];
  return { ...entry, ok: false, state, fixCommand, guidance: said ? `${guidance} (${said})` : guidance };
}
