import { closeSync, fstatSync, lstatSync, openSync, readdirSync, readSync, constants } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { appRootDirectory } from "./app-control-location.mjs";
import { ACTIVE_PROVIDER_IDS, PROVIDERS } from "./contracts/provider-catalog.mjs";
import {
  accountFolderConflictSentence,
  isAccountFolderEntryName,
  OWN_ENTRY_CHECKS,
} from "./contracts/account-preparation-check.mjs";
import { blockedAccountCommands } from "./spawn-credential-refusal.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { holderLabel, namedAgent } from "./run-reference.mjs";
import {
  CHECK_ERROR_SIGNED_OUT,
  formatLoginExpiryRow,
  formatSignedOutNote,
  formatSignedOutRow,
  mergeSignedOutDetails,
  parseLoginExpiresAtMs,
  parseSignedOutDetail,
  signedOutFromCheckError,
} from "./contracts/signed-out-detail.mjs";
import { RECOVERY_BOUNDARY_CAPABILITY } from "./recovery-pin.mjs";
import { ageAgo } from "./phrases.mjs";
import { formatPaceRate, windowPace } from "./usage-pace.mjs";

// The backend observes each registered login on its own host: the usage the
// app's account usage meter recorded there and whether a launch there finds
// the login signed in, by the rules automatic recovery decides with. This
// command only presents that. The backend keeps profile directory locators
// private, so a local backend's directory names are joined on this computer:
// each local profile directory carries the generation marker the backend
// fences launches with.
const PROFILE_GENERATION_FILE = ".dure-profile-generation-v1";
const MAX_PROFILE_GENERATION_BYTES = 192;
export const LOGIN_OBSERVATION_CAPABILITY = "account_recovery.login_observation.v1";
/** A backend that signs providers in on its own host with dure accounts add. */
export const SIGN_IN_CAPABILITY = "provider_credential_profile.sign_in.v1";
/** The providers such a backend signs in. */
export const SIGN_IN_PROVIDERS = ACTIVE_PROVIDER_IDS.filter((providerId) => PROVIDERS[providerId].backendSignIn);

/** `words` as one English list: "a", "a or b", "a, b or c". */
export function wordList(words, conjunction) {
  return words.length < 3 ? words.join(` ${conjunction} `)
    : `${words.slice(0, -1).join(", ")} ${conjunction} ${words.at(-1)}`;
}

function readBoundedFile(path, maxBytes) {
  let descriptor;
  try {
    if (!lstatSync(path).isFile()) return undefined;
    descriptor = openSync(path, constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0));
    const { size } = fstatSync(descriptor);
    if (size > maxBytes) return undefined;
    const buffer = Buffer.alloc(size);
    const read = readSync(descriptor, buffer, 0, size, 0);
    return buffer.subarray(0, read).toString("utf8");
  } catch {
    return undefined;
  } finally {
    if (descriptor !== undefined) closeSync(descriptor);
  }
}

/** Maps credential generations to this computer's provider profile directory
 * names. A generation claimed by more than one directory names neither. */
function readLocalProfileNames({ providerId, accountsRoot }) {
  const names = new Map();
  const ambiguous = new Set();
  const prefix = `${providerId}-`;
  let entries;
  try {
    entries = readdirSync(accountsRoot, { withFileTypes: true });
  } catch {
    return names;
  }
  for (const entry of entries) {
    if (!entry.isDirectory() || !entry.name.startsWith(prefix) || entry.name === prefix ||
        !/^[A-Za-z0-9_-]+$/u.test(entry.name)) continue;
    const content = readBoundedFile(join(accountsRoot, entry.name, PROFILE_GENERATION_FILE),
      MAX_PROFILE_GENERATION_BYTES);
    const generation = content?.endsWith("\n") ? content.slice(0, -1) : undefined;
    if (!isDureDomainIdV1(generation)) continue;
    if (names.has(generation)) ambiguous.add(generation);
    names.set(generation, entry.name);
  }
  for (const generation of ambiguous) names.delete(generation);
  return names;
}

/** Asks the backend to observe every registered login, which asks the provider
 * about each. Only a backend whose profile declares it is asked, since an
 * older backend refuses the field. */
function everyLogin(profile) {
  return profile?.expected?.capabilities?.includes(LOGIN_OBSERVATION_CAPABILITY) ? { observeLogins: true } : {};
}

/** Whether the backend runs on this computer, where its profile directories
 * can be named. */
export function onThisComputer(profile) {
  return profile.transport?.kind === "local";
}

/** The backend's observation of each login by credential generation, or
 * null from a backend that served none. */
export function observedLogins(result) {
  if (!Array.isArray(result?.logins)) return null;
  return new Map(result.logins
    .filter((login) => isDureDomainIdV1(login?.credentialGeneration))
    .map((login) => [login.credentialGeneration, login]));
}

function safeInteger(value) {
  return Number.isSafeInteger(value) ? value : null;
}

/** One limit window the backend observed, with its pace measured from the
 * reading that reported it. */
function pacedWindow(kind, window) {
  if (!Number.isFinite(window?.usedPercent)) return null;
  const { usedPercent } = window;
  const resetsAtMs = safeInteger(window.resetsAtMs);
  return { usedPercent, resetsAtMs,
    pace: windowPace({ usedPercent, resetsAtMs }, { kind, observedAtMs: safeInteger(window.capturedAtMs) }) };
}

/** The windows the provider names, each by `key`. */
function namedWindows(windows, kind, key) {
  return (Array.isArray(windows) ? windows : []).flatMap((window) => {
    const current = typeof window?.[key] === "string" ? pacedWindow(kind, window) : null;
    return current ? [{ [key]: window[key], ...current }] : [];
  });
}

const RESET_KINDS = new Set(["fiveHour", "weekly", "modelWeekly", "other"]);

/** The windows over one group of models whose length Dure knows, for pace. */
const GROUP_WINDOW_KINDS = new Map([["5h", "fiveHour"], ["weekly", "weekly"]]);

/** Each window over one group of the provider's models (Antigravity's), by
 * the provider's names for the group and the window. A backend that predates
 * them serves none. */
function groupWindows(windows) {
  return (Array.isArray(windows) ? windows : []).flatMap((window) => {
    if (typeof window?.group !== "string" || typeof window.window !== "string") return [];
    const current = pacedWindow(GROUP_WINDOW_KINDS.get(window.window) ?? "other", window);
    return current ? [{ group: window.group, window: window.window, ...current }] : [];
  });
}

/** The server's meter kinds for the 5-hour and weekly windows over every
 * model. A backend that predates reading them serves such a row as a window
 * Dure does not know. */
const GENERAL_METER_KINDS = new Map([["session", "fiveHour"], ["weekly_all", "weekly"]]);

/** The 5-hour and weekly windows, each once: the response's own report of a
 * window wins over a row repeating it. */
function generalWindows(usage) {
  const general = { fiveHour: pacedWindow("fiveHour", usage.fiveHour), weekly: pacedWindow("weekly", usage.weekly) };
  for (const window of Array.isArray(usage.otherWindows) ? usage.otherWindows : []) {
    const kind = GENERAL_METER_KINDS.get(window?.name);
    if (kind && !general[kind]) general[kind] = pacedWindow(kind, window);
  }
  return general;
}

/** The windows of the last reading that reset since with nothing newer read,
 * each `{kind, name, resetAtMs}`: when it reset, never a share used. `name`
 * is a model's or an unknown window's, null for the 5h and weekly windows. A
 * backend that predates them serves none. */
function resetWindows(windows) {
  return (Array.isArray(windows) ? windows : []).flatMap((window) => {
    const named = window?.kind === "modelWeekly" || window?.kind === "other";
    if (!RESET_KINDS.has(window?.kind) || !Number.isSafeInteger(window.resetAtMs) ||
        named !== (typeof window.name === "string" && window.name !== "")) return [];
    return [{ kind: window.kind, name: named ? window.name : null, resetAtMs: window.resetAtMs }];
  });
}

/** The app's latest renewal of an expired login through the provider's own
 * program, `{requestedAtMs, outcome, exitCode, error}`; null when none is
 * recorded or the backend predates it. */
function loginRenewal(renewal) {
  if (!Number.isSafeInteger(renewal?.requestedAtMs) || typeof renewal.outcome !== "string" ||
      !/^[A-Za-z]{1,32}$/u.test(renewal.outcome)) return null;
  return { requestedAtMs: renewal.requestedAtMs, outcome: renewal.outcome,
    exitCode: Number.isSafeInteger(renewal.exitCode) ? renewal.exitCode : null,
    error: typeof renewal.error === "string" && /^[a-z0-9_]{1,80}$/u.test(renewal.error) ? renewal.error : null };
}

/** The backend's usage for one login. `modelWeekly` holds each model's own
 * weekly window, `otherWindows` the windows Dure does not know, by the
 * provider's name, and `resetWindows` those of the last reading that reset
 * since. Credits, usage resets and the latest check exist only where the
 * provider's collector records them. Null when nothing is known. */
function usageSummary(usage) {
  if (!usage || typeof usage !== "object") return null;
  const { credits, lastCheck } = usage;
  return {
    ...generalWindows(usage),
    modelWeekly: namedWindows(usage.modelWeekly, "modelWeekly", "model"),
    otherWindows: namedWindows(usage.otherWindows, "other", "name")
      .filter(({ name }) => !GENERAL_METER_KINDS.has(name)),
    groupWindows: groupWindows(usage.groupWindows),
    resetWindows: resetWindows(usage.resetWindows),
    observedAtMs: safeInteger(usage.capturedAtMs),
    // An account past its window keeps working on purchased credits, so the
    // balance explains a full window that does not stop work.
    credits: credits && typeof credits === "object" ? { unlimited: credits.unlimited === true,
      balance: Number.isFinite(credits.balance) ? credits.balance : null } : null,
    usageResetsAvailable: safeInteger(usage.usageResetsAvailable),
    lastCheck: Number.isSafeInteger(lastCheck?.checkedAtMs) ? { checkedAtMs: lastCheck.checkedAtMs,
      error: typeof lastCheck.error === "string" && lastCheck.error ? lastCheck.error : null } : null,
    lastRenewal: loginRenewal(usage.lastRenewal),
  };
}

const ORGANIZATION_KINDS = ["personal", "company"];

/** The organization the backend's provider records for one login: its ID,
 * name and plan, and whether the plan makes it personal or a company's
 * (null for a plan Dure does not know). Null when the provider records none
 * or the backend does not report it. */
function organizationSummary(organization) {
  if (typeof organization?.id !== "string" || !organization.id) return null;
  const text = (value) => typeof value === "string" && value ? value : null;
  return { id: organization.id, name: text(organization.name), plan: text(organization.plan),
    kind: ORGANIZATION_KINDS.includes(organization.kind) ? organization.kind : null };
}

function signedOutFromCheck(usage) {
  const check = usage?.lastCheck;
  if (!check?.error) return null;
  if (usage.observedAtMs !== null && check.checkedAtMs < usage.observedAtMs) return null;
  return signedOutFromCheckError(check.error, check.checkedAtMs);
}

/** Standing Agent sign-out reports by credential generation (`signedOut`),
 * preserving when an agent first saw the provider refuse the sign-in. */
function signedOutLogins(result, providerId) {
  const logins = Array.isArray(result?.signedOut) ? result.signedOut : [];
  const reports = new Map();
  for (const login of logins) {
    if (login?.profile?.providerId !== providerId || !isDureDomainIdV1(login.profile.credentialGeneration)) continue;
    const generation = login.profile.credentialGeneration;
    const sinceMs = Number.isSafeInteger(login.signedOutAtMs) && login.signedOutAtMs > 0 ? login.signedOutAtMs : null;
    const detail = { sinceMs, lastSeen: sinceMs !== null ? "login_refused" : null };
    reports.set(generation, mergeSignedOutDetails(reports.get(generation), detail) ?? detail);
  }
  return reports;
}

/** Generations of the logins the backend says Dure ran an Agent on, or null
 * from a backend that predates the list, which says nothing either way. */
export function agentRanLogins(result, providerId) {
  if (!Array.isArray(result?.agentRan)) return null;
  return new Set(result.agentRan
    .filter((profile) => profile?.providerId === providerId &&
      isDureDomainIdV1(profile.credentialGeneration))
    .map((profile) => profile.credentialGeneration));
}

/** Whether the provider's recovery list names the login an agent runs on as
 * `referenceId` with `credentialGeneration`, by that ID or that credential,
 * as the backend decides which logins recovery shares agents among
 * (ProviderRecoveryPolicyV1::shares); null while the policy switches no
 * account (none, or switching off), when the list decides nothing. */
export function recoveryListing(policy) {
  if (policy?.enabled !== true || !Array.isArray(policy.accounts)) return null;
  const listed = policy.accounts.map((account) => account?.profile).filter(Boolean);
  return (referenceId, credentialGeneration) => listed.some((profile) =>
    profile.referenceId === referenceId || profile.credentialGeneration === credentialGeneration);
}

/** Where the backend says each login's own conversations stay once its account
 * shares the person's, and how many other files stay only there, by
 * generation, or null from a backend that predates sharing them. */
export function ownConversationFolders(result, providerId) {
  if (!Array.isArray(result?.ownConversations)) return null;
  return new Map(result.ownConversations
    .filter((profile) => profile?.providerId === providerId && isDureDomainIdV1(profile.credentialGeneration) &&
      typeof profile.keptFolder === "string" && profile.keptFolder)
    .map(({ credentialGeneration, keptFolder, staysBehind }) => [credentialGeneration, { keptFolder,
      ...(Number.isSafeInteger(staysBehind) && staysBehind > 0 ? { staysBehind } : {}) }]));
}

/** Registered logins whose folder holds conflicting own entries where Dure
 * links shared provider state, by credential generation, or null from a
 * backend that predates `blockedProfiles` (#3530). Unreadable folders stay
 * out of the list so unknown status never blocks switching. */
export function blockedProfileFolders(result, providerId) {
  if (!Array.isArray(result?.blockedProfiles)) return null;
  const blocked = new Map();
  for (const profile of result.blockedProfiles) {
    if (profile?.providerId !== providerId || !isDureDomainIdV1(profile.credentialGeneration) ||
        !OWN_ENTRY_CHECKS.includes(profile.check) || !Array.isArray(profile.entries) ||
        profile.entries.length === 0 || !profile.entries.every(isAccountFolderEntryName)) continue;
    const more = Number.isSafeInteger(profile.more) && profile.more > 0 ? profile.more : 0;
    blocked.set(profile.credentialGeneration, { check: profile.check, names: profile.entries, more });
  }
  return blocked;
}

/** Shown beside a login no Agent ran on: its provider may open on one-time
 * notices that wait for a person. */
const NO_AGENT_RAN = "No agent has run on this account through Dure yet";

function validProfiles(result, providerId) {
  const profiles = result?.profiles;
  return Array.isArray(profiles) && profiles.every((profile) =>
    profile?.providerId === providerId && isDureDomainIdV1(profile.referenceId) &&
    isDureDomainIdV1(profile.credentialGeneration)) ? profiles : null;
}

/** What people call a registered account: the name its backend keeps for the
 * login (#2659), else the one its recovery policy gives the ID, and its
 * profile directory when the backend runs on this computer. Each is
 * undefined when unknown. */
export function registeredAccountNames({ providerId, result, local, environment = process.env,
  homeDirectory = homedir() }) {
  const kept = new Map((Array.isArray(result?.names) ? result.names : [])
    .filter((entry) => typeof entry?.credentialGeneration === "string" &&
      typeof entry.name === "string" && entry.name.trim())
    .map((entry) => [entry.credentialGeneration, entry.name.trim()]));
  const names = new Map((Array.isArray(result?.policy?.accounts) ? result.policy.accounts : [])
    .filter((account) => typeof account?.name === "string" && account.name.trim())
    .map((account) => [account.profile?.referenceId, account.name.trim()]));
  const profileNames = local ? readLocalProfileNames({ providerId,
    accountsRoot: join(appRootDirectory(environment, homeDirectory), "accounts") }) : new Map();
  return ({ referenceId, credentialGeneration }) =>
    ({ name: kept.get(credentialGeneration) ?? names.get(referenceId),
      profileName: profileNames.get(credentialGeneration) });
}

/** One entry per registered credential. Client-local account IDs that the
 * backend aliased to one profile directory share its generation, so they are
 * one login; the policy-named ID is offered first. `signedIn` and `usage`
 * are what the backend observed on its host, `agentRan` whether Dure ran
 * an Agent on the login there, each null when unknown, and `recoveryListed`
 * whether the recovery list names it under every one of its IDs (a list
 * that names one ID under a replaced credential leaves the others out), null
 * while recovery switches no account. Returns null when the backend result
 * is not a profile list. */
function summarizeRegisteredAccounts({ providerId, result, local, environment, homeDirectory }) {
  const profiles = validProfiles(result, providerId);
  if (!profiles) return null;
  const signedOut = signedOutLogins(result, providerId);
  const agentRan = agentRanLogins(result, providerId);
  const observed = observedLogins(result);
  const blockedFolders = blockedProfileFolders(result, providerId);
  const listed = recoveryListing(result?.policy);
  const namesOf = registeredAccountNames({ providerId, result, local, environment, homeDirectory });
  const logins = new Map();
  for (const { referenceId, credentialGeneration } of profiles) {
    const ids = logins.get(credentialGeneration) ?? [];
    ids.push(referenceId);
    logins.set(credentialGeneration, ids);
  }
  return [...logins].map(([credentialGeneration, ids]) => {
    const referenceId = ids.find((id) => namesOf({ referenceId: id }).name) ?? ids[0];
    const { name, profileName } = namesOf({ referenceId, credentialGeneration });
    const login = observed?.get(credentialGeneration);
    const usage = usageSummary(login?.usage);
    const report = signedOut.get(credentialGeneration);
    const signedIn = report !== undefined ? false
      : typeof login?.signedIn === "boolean" ? login.signedIn : null;
    const backendSignedOut = parseSignedOutDetail(login?.signedOut);
    const signedOutDetail = signedIn === false
      ? mergeSignedOutDetails(
        report,
        backendSignedOut,
        backendSignedOut === null && report === undefined
          ? mergeSignedOutDetails(parseSignedOutDetail(login?.usage?.signedOut), signedOutFromCheck(usage))
          : null,
      ) : null;
    const loginExpiresAtMs = signedIn !== false
      ? parseLoginExpiresAtMs(login?.loginExpiresAtMs)
      : null;
    const blockedFolder = blockedFolders?.get(credentialGeneration);
    return {
      referenceId,
      aliasReferenceIds: ids.filter((id) => id !== referenceId),
      credentialGeneration,
      name: name ?? null,
      profileName: profileName ?? null,
      // An agent that found the sign-in expired outranks a stored login
      // that still looks valid to the backend.
      signedIn,
      ...(signedOutDetail ? { signedOut: signedOutDetail } : {}),
      ...(loginExpiresAtMs !== null ? { loginExpiresAtMs } : {}),
      ...(blockedFolder ? { blockedFolder } : {}),
      usage,
      organization: organizationSummary(login?.organization),
      ...(result.agents && { agents: ids.flatMap((id) => {
        const agents = result.agents[id];
        if (!Array.isArray(agents)) return [];
        return agents.flatMap((agent) => {
          const named = namedAgent(agent);
          if (!named) return [];
          const supersededBy = namedAgent(agent.supersededBy);
          return supersededBy ? [{ ...named, supersededBy }] : [named];
        });
      }) }),
      agentRan: agentRan ? agentRan.has(credentialGeneration) : null,
      recoveryListed: listed ? ids.every((id) => listed(id, credentialGeneration)) : null,
    };
  });
}

/** One provider's registered logins on a backend: the backend's `result`
 * and, as summarized above, its `accounts` (null when the result is not a
 * profile list). `observed` says whether the backend served its observation
 * of the logins; `observation` is the request field that asks for it, empty
 * for a caller that only needs what the backend recorded. Set
 * `includeProfileNames` to false to skip looking up local directories. */
export async function readRegisteredAccounts({ providerId, backend, requestBackend,
  observation = everyLogin(backend.profile), includeProfileNames = true,
  environment = process.env, homeDirectory = homedir() }) {
  const { result } = await requestBackend(backend.profile, {
    operation: "provider_recovery.get", requiredCapabilities: ["account_recovery.v1"],
    body: { schemaVersion: 1, providerId, ...observation },
  }, backend.transportOptions);
  return { providerId, result, policy: result?.policy ?? null, observed: observedLogins(result) !== null,
    // A backend that predates the boundary neither reports organizations nor keeps to them.
    boundary: backend.profile.expected?.capabilities?.includes(RECOVERY_BOUNDARY_CAPABILITY) === true,
    accounts: summarizeRegisteredAccounts({ providerId, result, local: includeProfileNames && onThisComputer(backend.profile),
      environment, homeDirectory }) };
}

function duration(ms) {
  const minutes = Math.max(0, Math.floor(ms / 60_000));
  if (minutes < 1) return "<1m";
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return minutes % 60 ? `${hours}h ${minutes % 60}m` : `${hours}h`;
  return hours % 24 ? `${Math.floor(hours / 24)}d ${hours % 24}h` : `${Math.floor(hours / 24)}d`;
}

const CHECK_FAILURES = {
  codex_usage_not_signed_in: "not signed in",
  codex_usage_login_expired: "login expired",
  claude_usage_not_signed_in: "not signed in",
  claude_usage_login_expired: "login expired",
  claude_usage_login_rejected: "login refused",
  claude_usage_rate_limited: "rate limited",
};

/** Check failures that last until Claude Code renews the login: the next
 * time the account is used, or when the app asks it to. */
const UNTIL_RENEWED = new Set(["claude_usage_login_expired"]);

/** How the latest check went: a failure that waits for the account's next
 * use, while no reading since shows it used, says since when its usage was
 * read; any other failure says when the check failed. */
function formatCheck(usage, nowMs) {
  const { lastCheck, observedAtMs } = usage;
  const observed = observedAtMs === null ? [] : [`observed ${duration(nowMs - observedAtMs)} ago`];
  if (!lastCheck?.error) return observed;
  const reason = CHECK_FAILURES[lastCheck.error] ??
    (/^[a-z0-9_]{1,80}$/u.test(lastCheck.error) ? lastCheck.error : "error");
  if (UNTIL_RENEWED.has(lastCheck.error) && !(observedAtMs > lastCheck.checkedAtMs)) {
    const since = observedAtMs === null ? "not checked yet" : `not checked for ${duration(nowMs - observedAtMs)}`;
    return [`${since} (${reason}; updates once Claude Code renews it on this backend's host)`];
  }
  return [...observed, `check failed ${duration(nowMs - lastCheck.checkedAtMs)} ago (${reason})`];
}

/** What a window Dure does not know reads as: the provider's name for it is
 * an identifier, not a name to show. */
const OTHER_WINDOW_LABEL = "another limit";

const RESET_LABELS = { fiveHour: () => "5h", weekly: () => "weekly", modelWeekly: (name) => `weekly ${name}`,
  other: () => OTHER_WINDOW_LABEL };

/** When each window of the last reading reset, under the label its current
 * reading would have; the weekly window alone once both general ones reset,
 * since it is the budget an idle account waits on. Windows that reset at one
 * moment fold into one entry ("weekly limits reset 2h ago"). */
function formatResets(resets, nowMs) {
  const weeklyReset = resets.some(({ kind }) => kind === "weekly");
  const moments = new Map();
  for (const reset of resets.filter(({ kind }) => !(kind === "fiveHour" && weeklyReset))) {
    moments.set(reset.resetAtMs, [...(moments.get(reset.resetAtMs) ?? []), reset]);
  }
  return [...moments].map(([resetAtMs, together]) => {
    const [only] = together;
    const label = together.length === 1 ? RESET_LABELS[only.kind](only.name)
      : together.every(({ kind }) => kind === "weekly" || kind === "modelWeekly") ? "weekly limits" : "limits";
    return `${label} reset ${duration(nowMs - resetAtMs)} ago`;
  });
}

/** The window's rate and, when that rate fills it before it resets, when. */
function formatPace(pace, kind, nowMs) {
  if (!pace) return [];
  const fill = pace.fillsAtMs === null ? []
    : [pace.fillsAtMs > nowMs ? `full in ${duration(pace.fillsAtMs - nowMs)}` : "full by now"];
  return [formatPaceRate(pace, kind), ...fill];
}

/** Lists the windows the provider currently describes, then those that reset
 * since the last reading; a provider that reports a weekly window alone has
 * no 5h limit to show. When `signedOut` is true, omits redundant "usage
 * unknown" and signed-out check failures already stated by the signed-out
 * summary. */
function formatUsage(usage, nowMs, { signedOut = false } = {}) {
  if (!usage) return signedOut ? null : "usage unknown";
  const window = (label, kind, value) => {
    const reset = value.resetsAtMs === null ? "reset time unknown"
      : `resets in ${duration(value.resetsAtMs - nowMs)}`;
    return `${label} ${Math.round(value.usedPercent)}% (${[reset, ...formatPace(value.pace, kind, nowMs)].join(", ")})`;
  };
  const windows = [["5h", "fiveHour", usage.fiveHour], ["weekly", "weekly", usage.weekly],
    ...(usage.modelWeekly ?? []).map((value) => [`weekly ${value.model}`, "modelWeekly", value]),
    ...(usage.otherWindows ?? []).map((value) => [OTHER_WINDOW_LABEL, "other", value]),
    ...(usage.groupWindows ?? []).map((value) => [`${value.group} ${value.window}`, "other", value])]
    .filter(([, , value]) => value).map(([label, kind, value]) => window(label, kind, value))
    .concat(formatResets(usage.resetWindows ?? [], nowMs));
  const { credits, usageResetsAvailable } = usage;
  const checkNotes = signedOut && usage.lastCheck?.error && Object.hasOwn(CHECK_ERROR_SIGNED_OUT, usage.lastCheck.error)
    ? (usage.observedAtMs === null ? [] : [`observed ${duration(nowMs - usage.observedAtMs)} ago`])
    : formatCheck(usage, nowMs);
  const parts = [
    ...(windows.length ? windows : signedOut ? [] : ["usage unknown"]),
    ...(credits?.unlimited ? ["unlimited credits"] : credits?.balance > 0
      ? [`credits ${credits.balance.toLocaleString("en-US", { maximumFractionDigits: 2 })}`] : []),
    ...(usageResetsAvailable > 0 ? [`usage resets ${usageResetsAvailable}`] : []),
    ...checkNotes,
  ];
  return parts.length ? parts.join(" · ") : null;
}

/** Where a login's work belongs, as automatic recovery decides with it. */
function formatOrganization(organization) {
  if (!organization) return "organization unknown";
  const plan = organization.plan ?? "plan unknown";
  if (organization.kind === "personal") return `personal plan (${plan})`;
  const name = organization.name ?? organization.id;
  return organization.kind === "company" ? `organization ${name} (${plan})`
    : `organization ${name} (${plan}, not known as personal or company)`;
}

function accountLabel({ name, profileName }) {
  if (name && profileName && name !== profileName) return `${name} (${profileName})`;
  return name ?? profileName ?? "name unknown";
}

/** A shell word for the profile directory, under ~ when it lies in HOME. */
function shellPath(path, homeDirectory) {
  const display = path.startsWith(`${homeDirectory}/`) ? `~/${path.slice(homeDirectory.length + 1)}` : path;
  if (/^[A-Za-z0-9_./~-]+$/u.test(display)) return display;
  return `'${path.replaceAll("'", "'\\''")}'`;
}

/** The provider's own sign-in, pointed at each signed-out profile directory. */
function signInLines({ providerId, accounts, environment, homeDirectory }) {
  const provider = ACTIVE_PROVIDER_IDS.includes(providerId) ? PROVIDERS[providerId] : undefined;
  const signedOut = accounts.filter(({ signedIn, profileName }) => signedIn === false && profileName);
  if (!signedOut.length || !provider?.configEnv || !provider.loginCmd) return [];
  const accountsRoot = join(appRootDirectory(environment, homeDirectory), "accounts");
  const login = provider.localLoginCmd ?? provider.loginCmd;
  return ["A signed-out login stops at the provider's sign-in screen. Sign it in on this computer first:",
    ...signedOut.map(({ profileName }) => `  ${provider.configEnv}=` +
      `${shellPath(join(accountsRoot, profileName), homeDirectory)} ${login}`)];
}

function policyState(policy) {
  if (!policy) return "not configured";
  return `${policy.enabled ? "on" : "off"}, revision ${policy.revision}`;
}

function agentSummary({ name, supersededBy, running, latestTurnAgeMs, model }) {
  if (supersededBy) return `${name} (superseded by ${holderLabel(supersededBy)})`;
  if (running === undefined) return name;
  const state = running === null ? "unknown" : running ? "running" : "not running";
  const when = latestTurnAgeMs === null ? "last turn unknown" : ageAgo(latestTurnAgeMs);
  return `${name} (${state}, ${when}${model ? `, ${model}` : ""})`;
}

function agentNote(agents) {
  const shown = agents.slice(0, 3).map(agentSummary).join(", ");
  const rest = agents.slice(3);
  const running = rest.filter((agent) => agent.running).length;
  return `Agents: ${shown}` + (rest.length ? ` and ${rest.length} more` : "") + (running ? ` (${running} running)` : "");
}

/** What `dure accounts list` notes under an account whose folder holds its own
 * conflicting entries where Dure links shared provider state (#5218). */
function formatBlockedFolderNote(blockedFolder, { providerId, accountId, backendId }) {
  const sentence = accountFolderConflictSentence(blockedFolder);
  if (!sentence) return null;
  const { separateSignIn, forget } = blockedAccountCommands({ providerId, accountId, backendId });
  return `${sentence} Sign in separately: ${separateSignIn}.` + (forget ? ` Forget this ID: ${forget}.` : "");
}

/** A row per login, with its notes, as dure accounts list shows them. */
export function accountRows({ accounts, boundary, providerId, backendId }, nowMs) {
  const lines = [];
  const idWidth = Math.max(0, ...accounts.map(({ referenceId }) => referenceId.length));
  const labelWidth = Math.max(0, ...accounts.map((account) => accountLabel(account).length));
  for (const account of accounts) {
    const isSignedOut = account.signedIn === false;
    const expiryRow = !isSignedOut ? formatLoginExpiryRow(account.loginExpiresAtMs, nowMs) : null;
    const summary = [
      isSignedOut ? formatSignedOutRow(account.signedOut, nowMs) : null,
      expiryRow,
      account.blockedFolder ? "folder conflict" : null,
      account.recoveryListed === false ? NOT_LISTED : null,
      boundary ? formatOrganization(account.organization) : null,
      formatUsage(account.usage, nowMs, { signedOut: isSignedOut }),
    ].filter(Boolean).join(" · ");
    lines.push(`  ${account.referenceId.padEnd(idWidth)}  ${accountLabel(account).padEnd(labelWidth)}  ${summary}`);
    const signedOutNote = isSignedOut ? formatSignedOutNote(account.signedOut, providerId) : null;
    const blockedNote = account.blockedFolder
      ? formatBlockedFolderNote(account.blockedFolder, { providerId, accountId: account.referenceId, backendId })
      : null;
    const notes = [
      ...(signedOutNote ? [signedOutNote] : []),
      ...(blockedNote ? [blockedNote] : []),
      ...(account.aliasReferenceIds.length ? [`same login, also registered as ${account.aliasReferenceIds.join(", ")}`] : []),
      ...(account.agents?.length ? [agentNote(account.agents)] : []),
      ...(account.agentRan === false ? [NO_AGENT_RAN] : []),
    ];
    lines.push(...notes.map((note) => `${" ".repeat(idWidth + 4)}${note}`));
  }
  return lines;
}

/** Marks a login the recovery list leaves out while recovery switches accounts. */
const NOT_LISTED = "not on the recovery list";

/** One provider's heading and a row per login. */
function providerLines({ providerId, policy, accounts, boundary, result }, backendId, nowMs) {
  const lines = [`${providerId} accounts on backend ${backendId} (automatic recovery: ${policyState(policy)})`];
  if (accounts.length === 0) lines.push(`  No ${providerId} accounts are registered on this backend.`);
  lines.push(...accountRows({ accounts, boundary, providerId, backendId }, nowMs));
  for (const keep of result?.accountKeeps ?? []) {
    if (typeof keep?.accountId === "string" && Array.isArray(keep.projectIds)) {
      lines.push("  " + keep.accountId + " is kept for " + keep.projectIds.join(", ") + ".");
    }
  }
  for (const group of Array.isArray(policy?.groups) ? policy.groups : []) {
    lines.push(`  recovery group ${group.name}: ${group.accounts.join(", ")}`);
  }
  return lines;
}

/** The registered logins of one or more providers on one backend, each
 * provider from readRegisteredAccounts, then what applies to all of them. */
export function formatRegisteredAccounts({ backend, listings, nowMs = Date.now(),
  environment = process.env, homeDirectory = homedir() }) {
  const backendId = backend.profile.id;
  const lines = listings.flatMap((listing) => providerLines(listing, backendId, nowMs));
  if (listings.some(({ observed }) => !observed)) {
    lines.push(`Usage and sign-in checks are unknown because backend ${backendId} does not report them; update Dure on its host.`);
  }
  if (!onThisComputer(backend.profile)) {
    lines.push(`Profile directory names are read from this computer, so they are unknown for remote backend ${backendId}.`);
  }
  lines.push(...listings.flatMap(({ providerId, accounts }) =>
    signInLines({ providerId, accounts, environment, homeDirectory })));
  if (listings.some(({ boundary }) => boundary)) {
    lines.push("Automatic recovery moves an agent only within a recovery group when either account is named " +
      "in one; otherwise to an account of its own organization or between two personal plans " +
      "(an unknown organization or plan counts as another one).");
  }
  if (listings.some(({ accounts }) => accounts.some(({ recoveryListed }) => recoveryListed === false))) {
    lines.push(`An account ${NOT_LISTED} is one automatic recovery never moves an agent to, and an agent on it ` +
      "stays there at its limit unless dure runs recovery NAME on turned recovery on for that agent. " +
      "dure recovery put changes the list; copy its accounts from get --json.");
  }
  lines.push("Switch with: dure runs switch-account RUN --account NAME, or an account ID. Any ID of one login selects the same credential.");
  lines.push("Use the provider's default login, which needs no registration: dure runs switch-account RUN --account default --confirm-restart");
  lines.push(addLine(listings.map(({ providerId }) => providerId), backendId,
    backend.profile.expected?.capabilities?.includes(SIGN_IN_CAPABILITY) === true));
  return lines.join("\n");
}

/** How to add a login to the backend: sign a provider in there when the
 * backend can, or register one signed in there by hand. */
function addLine(providerIds, backendId, signsIn) {
  const register = (provider) => `dure accounts register ${provider} --dir NAME --backend ${backendId}`;
  if (providerIds.length === 1 || !signsIn) {
    const provider = providerIds.length === 1 ? providerIds[0] : "PROVIDER";
    return signsIn && SIGN_IN_PROVIDERS.includes(provider)
      ? `Sign ${provider} in on this backend's host: dure accounts add ${provider} --backend ${backendId} (see dure accounts help)`
      : `Add a login signed in on this backend's host: ${register(provider)} (see dure accounts help)`;
  }
  return `Sign ${wordList(SIGN_IN_PROVIDERS, "or")} in on this backend's host: dure accounts add PROVIDER ` +
    `--backend ${backendId}, or add a login signed in there: ${register("PROVIDER")} (see dure accounts help)`;
}
