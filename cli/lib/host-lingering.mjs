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
/** Where it waits until the backend has made its own folder: the install asks
 * before anything of Dure's is there, and only the backend's own code creates
 * that folder, which it checks first. */
const PENDING_LINGERING_RECORD = "$HOME/.cache/dure-backend-install-lingering";

/**
 * Defines `enable_lingering` for a host's script: it asks logind to let this
 * user linger, saying why when it refuses, and notes when that turned it on,
 * so that removing the backend can tell (#2245). KEEP_LINGERING_RECORD puts the
 * note in its place. One that can't be written is left out: lingering then
 * counts as the person's.
 */
export const DEFINE_ENABLE_LINGERING = `enable_lingering() {
  lingered=$(${LINGERING_STATE} 2>/dev/null)
  loginctl enable-linger "$(id -un)" </dev/null
  asked=$?
  [ "$lingered" = Linger=no ] || return $asked
  rm -f "${LINGERING_RECORD}" "${PENDING_LINGERING_RECORD}" 2>/dev/null
  if [ "$asked" = 0 ] && [ "$(${LINGERING_STATE} 2>/dev/null)" = Linger=yes ]; then
    (mkdir -p "$HOME/.cache" && umask 077 && date -u +%Y-%m-%dT%H:%M:%SZ > "${PENDING_LINGERING_RECORD}") 2>/dev/null
  fi
  return $asked
}
`;

/** Puts the note in its place once the backend's folder is there. */
export const KEEP_LINGERING_RECORD = `[ -f "${PENDING_LINGERING_RECORD}" ] && [ -d "${LINGERING_RECORD.slice(0, LINGERING_RECORD.lastIndexOf("/"))}" ] && mv -f "${PENDING_LINGERING_RECORD}" "${LINGERING_RECORD}" 2>/dev/null`;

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
