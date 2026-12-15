/** What lets this user linger on a host that leaves it to an administrator. */
export const LINGERING_FIX_COMMAND: "sudo loginctl enable-linger $USER";

/** Asks logind to let this user linger. It says why when it refuses. */
export const ENABLE_LINGERING: string;

/** Prints `Linger=yes` or `Linger=no`. */
export const LINGERING_STATE: string;

/** Prints, within a logind login only, the login's user, logind's settings
 * for ending a user's processes at logout and the user's `Linger`. */
export const LOGOUT_FACTS_SCRIPT: string;

/** What `LOGOUT_FACTS_SCRIPT` printed, by name. */
export interface LogoutFacts {
  readonly loginUser?: string;
  readonly KillUserProcesses?: string;
  readonly KillOnlyUsers?: string;
  readonly KillExcludeUsers?: string;
  readonly Linger?: string;
}

/** Whether the login's user stops having processes at logout: the host ends
 * them, and the user doesn't linger there. */
export function stopsAtLogout(facts: LogoutFacts): boolean;
