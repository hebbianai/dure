// The systemd user service that starts a Linux host's backend when the host
// boots: its unit, the commands that set it up, and what their answers mean.
// `dure backend install` runs them on the host.
//
// The service only runs `dure backend activate`, which stays the one owner of
// starting and replacing a backend, so an update hands over as it does without
// the service. The backend and its agents then belong to the service, which
// decides these lines of the unit:
// - KillMode=process: stopping the service must not end agents.
// - ConditionPathExists: systemd ends every user service at the user's last
//   logout, unless the user may linger. The service starts only then; otherwise
//   the backend runs outside it, as `dure backend activate` starts it.
// - TasksMax: a service gets fewer tasks than a login session by default, and
//   agents run builds.
// - Restart: a slow boot can outlast the time activation waits for the backend.

const SERVICE = "dure-backend.service";
const UNITS = "$HOME/.config/systemd/user";
const WANTED_BY_BOOT = `${UNITS}/default.target.wants`;
const ACTIVATE = "%h/.local/bin/dure backend activate";

const UNIT = Object.freeze([
  "# Written by dure backend install each time it runs. Change it with",
  "# systemctl --user edit dure-backend, which keeps your changes apart.",
  "[Unit]",
  "Description=Dure backend",
  "ConditionPathExists=/var/lib/systemd/linger/%u",
  "StartLimitIntervalSec=10min",
  "StartLimitBurst=5",
  "",
  "[Service]",
  "Type=oneshot",
  "RemainAfterExit=yes",
  `ExecStart=${ACTIVATE}`,
  `ExecReload=${ACTIVATE}`,
  "KillMode=process",
  "Restart=on-failure",
  "RestartSec=30",
  "TimeoutStartSec=2min",
  "TasksMax=infinity",
  "",
  "[Install]",
  "WantedBy=default.target",
]);

/** Files the commands write, for the install to put back if it fails. */
export const BOOT_SERVICE_PATHS = Object.freeze([
  `${UNITS}/${SERVICE}`,
  `${WANTED_BY_BOOT}/${SERVICE}`,
]);

/** An SSH command without a login session has no runtime directory set. */
const USER_MANAGER = 'export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"';
const RELOAD_UNITS = "systemctl --user daemon-reload";

/**
 * Sets the service up and starts the backend in it. No command can fail the
 * install: the `key=value` lines at the end of each part say how the host
 * stands, and anything else printed says why. Lingering comes first because it
 * starts the user's systemd on a host where nothing else has.
 */
export const BOOT_SERVICE_COMMANDS = Object.freeze([
  USER_MANAGER,
  "system=$(systemctl is-system-running 2>/dev/null) || :",
  'echo "system=$system"',
  `if [ "\${system:-offline}" != offline ]; then ${[
    `mkdir -p "${WANTED_BY_BOOT}" 2>&1 || :`,
    `{ ${UNIT.map((line) => `echo "${line}"`).join("; ")}; } 2>&1 > "${UNITS}/${SERVICE}" || :`,
    `ln -sfn "../${SERVICE}" "${WANTED_BY_BOOT}/${SERVICE}" 2>&1 || :`,
    'loginctl enable-linger "$(id -un)" </dev/null 2>&1 || :',
    'loginctl show-user "$(id -un)" --property=Linger 2>&1 || :',
    `tries=0; until ${RELOAD_UNITS} 2>/dev/null || [ $tries -ge 10 ]; do tries=$((tries + 1)); sleep 1; done`,
    `systemctl --user reload-or-restart ${SERVICE} </dev/null 2>&1 || :`,
    `systemctl --user show ${SERVICE} --property=ActiveState 2>&1 || :`,
  ].join("; ")}; fi`,
]);

/** Makes systemd forget the unit once the install put its files back. */
export const BOOT_SERVICE_FORGET = `${USER_MANAGER}; ${RELOAD_UNITS} >/dev/null 2>&1 || :`;

const OBSTACLES = Object.freeze({
  no_systemd: {
    fixCommand: "dure backend activate",
    guidance: "that host does not run systemd. Run dure backend activate there after each restart.",
  },
  lingering_off: {
    fixCommand: "sudo loginctl enable-linger $USER",
    guidance:
      "that host runs this user's services only during a login. Run sudo loginctl enable-linger $USER there once; the service is already set up.",
  },
  not_started: {
    fixCommand: "systemctl --user status dure-backend",
    guidance: "its dure-backend service did not start. Run systemctl --user status dure-backend there to see why.",
  },
});

function obstacle({ system, Linger, ActiveState }) {
  if (!system || system === "offline") return "no_systemd";
  if (Linger !== "yes") return "lingering_off";
  return ActiveState === "active" ? null : "not_started";
}

/**
 * Whether the host starts its backend when it boots, from the `key=value`
 * facts the commands printed, and what to run there when it does not. `detail`
 * is what the host printed besides them.
 */
export function assessBootService(facts, detail) {
  const state = obstacle(facts);
  return state === null
    ? { ok: true, state: "enabled" }
    : { ok: false, state, ...OBSTACLES[state], ...(detail ? { detail } : {}) };
}
