/**
 * The account answer's wire shapes, as the paired computer sends them for one
 * session (`dure_hub_protocol::session_account`, #287): its accounts, their
 * usage and whether an agent ran on each.
 */

/** The usage the paired computer's account selector shows for one account. */
export interface SessionAccountUsage {
  /** 0–100, rounded as the computer draws it. */
  used_percent: number;
  window: "five_hour" | "weekly";
  /** The computer's compact duration, e.g. `3h 40m`. Absent when not reported. */
  resets_in?: string | null;
}

/**
 * A limit the provider keeps beside the account's general one, such as one
 * model's own weekly window. It can be full while the general one has room.
 */
export interface SessionAccountSeparateLimit {
  /** The provider's name for it (a model name). Absent when it gave none. */
  name?: string | null;
  /** 0–100, rounded as the computer draws it. */
  used_percent: number;
  /** Absent when the provider does not say which period it covers. */
  window?: "five_hour" | "weekly" | null;
  /** The computer's compact duration, e.g. `1d 2h`. Absent when not reported. */
  resets_in?: string | null;
}

/** When and how the paired computer observed an account signed out. */
export interface SessionAccountSignedOut {
  /** Epoch milliseconds when this signed-out stretch was first observed. */
  since_ms?: number | null;
  /** The last signed-out fact observed (`login_refused`, `login_expired`,
   * `not_signed_in`, `no_stored_login`, or a newer unknown code). */
  last_seen?: string | null;
}

/** What the person read before confirming an account switch outside a
 * project's allowed accounts (#4643 Step B). */
export interface OutsideProjectConfirm {
  agent_id: string;
  project_id: string;
  project_name: string;
  set_tag: string;
}

/** One account the computer's selector offers for a session's provider. */
export interface SessionAccountChoice {
  /** Absent: the provider's default account. */
  account_id?: string | null;
  /** Absent for the default account, which the phone names itself. */
  label?: string | null;
  current: boolean;
  /** A switch to this account waits until the session is idle. */
  pending: boolean;
  /** Absent when nothing was observed — never drawn as 0% or 100%. */
  usage?: SessionAccountUsage | null;
  /** The separate limits in use. Absent from a computer that predates them. */
  separate_limits?: SessionAccountSeparateLimit[] | null;
  /** Whether the computer's Dure ran an agent on this account. Absent when it
   * does not know (an older computer, the default account): never drawn as
   * "no agent ran". */
  agent_ran?: boolean | null;
  /** Nothing names this login: the phone names it with its id. Absent from
   * a computer that predates this, whose `label` names it instead. */
  unnamed?: boolean | null;
  /** Present when the paired computer observed this account signed out. */
  signed_out?: SessionAccountSignedOut | null;
  /** Epoch milliseconds when the provider says this sign-in ends, when known
   * and still signed in. */
  login_expires_at_ms?: number | null;
  /** Present when the session's project restricts its allowed accounts and
   * this account is not in that set; carries the project's display name.
   * Absent when allowed, unrestricted, or from an older computer. */
  outside_project?: string | null;
  /** Present when the computer's main window can carry out a confirmed switch
   * to this outside-project account from an allowed phone (#4643 Step B).
   * Absent when allowed, when no main window serves the hub, or from an older
   * computer. On a remote server that goes by another computer's key, the
   * phone learns that on refusal. */
  outside_project_confirm?: OutsideProjectConfirm | null;
}

type SessionAccountOutcomeKind =
  | "listed"
  | "switched"
  | "scheduled"
  | "in_progress"
  | "refused";

/** The computer's answer to an account read or switch. A refusal is a result. */
export interface SessionAccountOutcome {
  outcome: SessionAccountOutcomeKind;
  /** The session these accounts belong to, when the computer names it. */
  session_id?: string | null;
  accounts: SessionAccountChoice[];
  detail: string | null;
  code: string | null;
}
