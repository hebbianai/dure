// Whether a Linux host keeps what Dure starts there after the SSH login that
// started it ends, and asking the host to (#1948, #1429).
//
// logind gives each login its own control group. A host set to end a user's
// processes at logout (`KillUserProcesses=yes` in logind.conf, or the user named
// in `KillOnlyUsers`) ends everything in it when the login closes. The backend
// and each agent's Hmux Host leave the login for a scope of the user's systemd
// (`hmux-local-platform`'s `user_scope`), but only while the user lingers:
// without lingering that systemd stops at the last logout as well. Lingering
// stays the person's choice; Dure asks for it where its own processes need it.

/** What lets this user linger on a host that leaves it to an administrator. */
export const LINGERING_FIX_COMMAND = "sudo loginctl enable-linger $USER";

/** Prints `Linger=yes` or `Linger=no`. */
export const LINGERING_STATE = 'loginctl show-user "$(id -un)" --property=Linger </dev/null';

/** Where the host keeps that Dure turned lingering on, and when. It is there
 * only for a user logind said did not linger just before Dure asked: one who
 * already did, or whose state couldn't be read, may have chosen it. */
const LINGERING_RECORD = "$HOME/.dure/backend/lingering-turned-on";

/**
 * Defines `enable_lingering` for a host's script: it asks logind to let this
 * user linger, saying why when it refuses, and keeps LINGERING_RECORD, so that
 * removing the backend can tell what it turned on (#2245). A record that can't
 * be written is left out: lingering then counts as the person's.
 */
export const DEFINE_ENABLE_LINGERING = `enable_lingering() {
  record="${LINGERING_RECORD}"
  lingered=$(${LINGERING_STATE} 2>/dev/null)
  loginctl enable-linger "$(id -un)" </dev/null
  asked=$?
  if [ "$lingered" = Linger=no ]; then
    if [ "$(${LINGERING_STATE} 2>/dev/null)" = Linger=yes ]; then
      (
        umask 077
        mkdir -p "\${record%/*}" && date -u +%Y-%m-%dT%H:%M:%SZ > "$record.$$" && mv -f "$record.$$" "$record"
      ) 2>/dev/null
    else
      rm -f "$record"
    fi
  fi
  return $asked
}
`;

/**
 * `key=value` facts about the logind login an SSH command runs in, for
 * `stopsAtLogout`. A command outside such a login prints none: logind ends
 * nothing else at logout. `loginctl show-session` without a session states
 * logind's own settings. It ends with success whatever loginctl answered.
 */
export const LOGOUT_FACTS_SCRIPT = `if [ -n "\${XDG_SESSION_ID:-}" ] && command -v loginctl >/dev/null 2>&1; then
  printf 'loginUser=%s\\n' "$(id -un)"
  loginctl show-session --property=KillUserProcesses --property=KillOnlyUsers --property=KillExcludeUsers </dev/null 2>/dev/null
  ${LINGERING_STATE} 2>/dev/null || :
fi
`;

const users = (list) => (list ?? "").split(" ").filter(Boolean);

/** Whether logind ends a login's processes when it closes, as logind decides:
 * never for an excluded user (root while none is named), only for the named
 * users while some are, and otherwise as `KillUserProcesses` says. */
function logoutEndsProcesses({ loginUser, KillUserProcesses, KillOnlyUsers, KillExcludeUsers }) {
  const excluded = users(KillExcludeUsers);
  if (excluded.length === 0 ? loginUser === "root" : excluded.includes(loginUser)) return false;
  const only = users(KillOnlyUsers);
  return only.length > 0 ? only.includes(loginUser) : KillUserProcesses === "yes";
}

/**
 * Whether the backend and agents an SSH login starts on the host stop when
 * that login ends, from LOGOUT_FACTS_SCRIPT's facts: logind ends the login's
 * processes, and the user does not linger.
 */
export function stopsAtLogout(facts) {
  return Boolean(facts.loginUser) && logoutEndsProcesses(facts) && facts.Linger !== "yes";
}
