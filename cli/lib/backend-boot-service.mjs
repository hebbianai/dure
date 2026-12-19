// The systemd user service that starts a Linux host's backend when the host
// boots: its unit, the script that sets it up, and what the host's answers
// mean. `dure backend install` runs the script once the backend is installed.
//
// The service only runs `dure backend activate`, which stays the one owner of
// starting and replacing a backend. While one is running the service joins it,
// so setting the service up moves no backend and no agent. The backend it
// starts at boot, and each agent, move into scopes of their own as they start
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
// - Restart: a slow boot can outlast the time activation waits for the backend.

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
export const ACTIVATE_COMMAND = "exec ~/.local/bin/dure backend activate";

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
ExecStart=%s -lc "${ACTIVATE_COMMAND}"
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
