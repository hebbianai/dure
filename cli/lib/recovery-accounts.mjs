import { createHash } from "node:crypto";
import { closeSync, fstatSync, lstatSync, openSync, readdirSync, readSync, realpathSync, constants }
  from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { appRootDirectory } from "./app-control-location.mjs";
import { runBoundedCommand } from "./bounded-command.mjs";
import { PROVIDERS } from "./contracts/provider-catalog.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { formatPaceRate, windowPace } from "./usage-pace.mjs";

// The backend keeps profile directory locators private, so names, sign-in and
// usage are joined on this computer: each local profile directory carries the
// generation marker the backend fences launches with. Usage comes from the
// caches the app's account usage meter reads: the app's account usage check
// keys each provider's readings by account ID, and Claude's statusLine
// collector writes one per profile directory, its fallback.
const PROFILE_GENERATION_FILE = ".dure-profile-generation-v1";
const MAX_PROFILE_GENERATION_BYTES = 192;
const MAX_CLAUDE_USAGE_CACHE_BYTES = 64 * 1024;
const MAX_USAGE_CHECK_CACHE_BYTES = 4 * 1024 * 1024;
const USAGE_CHECK_CACHES = { claude: "claude-usage-snapshots.json", codex: "codex-usage-snapshots.json" };
const USAGE_READERS = { claude: claudeUsageReader, codex: codexUsageReader };
const SIGN_IN_READERS = { claude: claudeSignInReader };
const CLAUDE_CREDENTIAL_FILE = ".credentials.json";
const KEYCHAIN_LOOKUP_TIMEOUT_MS = 5_000;
const KEYCHAIN_ITEM_NOT_FOUND = 44;
const CLAUDE_AUTH_STATUS_TIMEOUT_MS = 10_000;
const MAX_CLAUDE_AUTH_STATUS_BYTES = 64 * 1024;
// The backend launches a selected Claude profile with these roots set to the
// profile directory and these selectors removed, as
// crates/dure-app/src/provider_credential_profile.rs declares them.
export const CLAUDE_LAUNCH_STATE_ROOTS = ["CLAUDE_CONFIG_DIR", "ANTHROPIC_CONFIG_DIR"];
export const CLAUDE_LAUNCH_ENVIRONMENT_REMOVALS = [
  "ANTHROPIC_API_KEY",
  "ANTHROPIC_AUTH_TOKEN",
  "ANTHROPIC_FEDERATION_RULE_ID",
  "ANTHROPIC_ORGANIZATION_ID",
  "ANTHROPIC_PROFILE",
  "CLAUDE_CODE_OAUTH_TOKEN",
  "CLAUDE_CODE_USE_ANTHROPIC_AWS",
  "CLAUDE_CODE_USE_BEDROCK",
  "CLAUDE_CODE_USE_FOUNDRY",
  "CLAUDE_CODE_USE_MANTLE",
  "CLAUDE_CODE_USE_VERTEX",
];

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

function secondsToMs(seconds) {
  return Number.isSafeInteger(seconds) ? seconds * 1000 : null;
}

/** One provider-reported limit window of the given kind, from the reading
 * taken at observedAtMs, with its pace; a window that has reset since the
 * capture no longer describes current use. */
function usageWindow(kind, usedPercent, resetsAtSeconds, { nowMs, observedAtMs }) {
  if (typeof usedPercent !== "number" || !Number.isFinite(usedPercent)) return null;
  if (resetsAtSeconds != null && !Number.isSafeInteger(resetsAtSeconds)) return null;
  const resetsAtMs = resetsAtSeconds == null ? null : resetsAtSeconds * 1000;
  if (resetsAtMs !== null && resetsAtMs <= nowMs) return null;
  return { usedPercent, resetsAtMs, pace: windowPace({ usedPercent, resetsAtMs }, { kind, observedAtMs }) };
}

/** A window is null when the provider did not report it or it reset after
 * the capture. `modelWeekly` holds each model's own weekly window and
 * `otherWindows` the windows Dure does not know, by the provider's name.
 * Credits, usage resets and the latest check exist only where the provider's
 * collector records them. */
function usageSummary({ fiveHour = null, weekly = null, modelWeekly = [], otherWindows = [],
  capturedAtSeconds, credits = null, usageResetsAvailable = null, lastCheck = null }) {
  if (!fiveHour && !weekly && !modelWeekly.length && !otherWindows.length && !credits &&
      usageResetsAvailable === null && !lastCheck) return null;
  return { fiveHour, weekly, modelWeekly, otherWindows, observedAtMs: secondsToMs(capturedAtSeconds),
    credits, usageResetsAvailable, lastCheck };
}

function readJson(path, maxBytes) {
  try {
    return JSON.parse(readBoundedFile(path, maxBytes) ?? "null");
  } catch {
    return null;
  }
}

/** The app's account usage check for one provider: every entry, kept
 * whatever its credential, for `loginCheck` to pick a login's entries from. */
function readUsageCheck(appRoot, providerId) {
  const cache = readJson(join(appRoot, USAGE_CHECK_CACHES[providerId]), MAX_USAGE_CHECK_CACHE_BYTES);
  return cache?.schemaVersion === 1 && Array.isArray(cache.snapshots)
    ? cache.snapshots.filter((entry) => entry && typeof entry === "object") : [];
}

/** A login's newest successful reading among its account IDs, and its newest
 * check, which may have failed since and keeps the last reading. */
function loginCheck(snapshots, referenceIds) {
  const login = snapshots.filter((entry) => referenceIds.includes(entry.credentialId));
  const attempt = newestBy(login, "attemptedAt");
  return { snapshot: newestBy(login, "capturedAt"),
    lastCheck: attempt ? { checkedAtMs: attempt.attemptedAt * 1000,
      error: typeof attempt.error === "string" && attempt.error ? attempt.error : null } : null };
}

const CLAUDE_MODEL_NAME = /^[\p{L}\p{N}][\p{L}\p{N} ._-]{0,63}$/u;
const CLAUDE_WINDOW_NAME = /^[a-z0-9_]{1,64}$/u;

/** Claude's windows from the app's account usage check, and the statusLine
 * collector's cache (one file per profile directory under the platform home)
 * as the fallback. The newer of the two gives the 5-hour and weekly windows;
 * each model's own weekly window comes only from the check. */
function claudeUsageReader({ appRoot, homeDirectory, nowMs }) {
  const root = join(homeDirectory, ".dure", "usage", "claude-rate-limits");
  const snapshots = readUsageCheck(appRoot, "claude");
  return ({ profileName, referenceIds }) => {
    const { snapshot, lastCheck } = loginCheck(snapshots, referenceIds);
    const windows = Array.isArray(snapshot?.windows)
      ? snapshot.windows.filter((window) => window && typeof window === "object") : [];
    const checkReading = { nowMs, observedAtMs: secondsToMs(snapshot?.capturedAt) };
    const checked = (window) => usageWindow(window?.kind, window?.usedPercent, window?.resetsAt, checkReading);
    const limits = profileName
      ? readJson(join(root, `${profileName}.json`), MAX_CLAUDE_USAGE_CACHE_BYTES) : null;
    const lineReading = { nowMs, observedAtMs: secondsToMs(limits?.captured_at) };
    const line = (kind, value) => Number.isSafeInteger(value?.resets_at)
      ? usageWindow(kind, value.used_percentage, value.resets_at, lineReading) : null;
    const fromLine = Number.isSafeInteger(limits?.captured_at) &&
      !(Number.isSafeInteger(snapshot?.capturedAt) && snapshot.capturedAt >= limits.captured_at);
    const general = (kind) => checked(windows.find((window) => window.kind === kind));
    const scoped = (kind, valid, key) => windows
      .filter((window) => window.kind === kind && typeof window[key] === "string" && valid.test(window[key]))
      .flatMap((window) => {
        const current = checked(window);
        return current ? [{ [key === "id" ? "name" : key]: window[key], ...current }] : [];
      });
    return usageSummary({
      fiveHour: fromLine ? line("fiveHour", limits.rate_limits?.five_hour) : general("fiveHour"),
      weekly: fromLine ? line("weekly", limits.rate_limits?.seven_day) : general("weekly"),
      modelWeekly: scoped("modelWeekly", CLAUDE_MODEL_NAME, "model"),
      otherWindows: scoped("other", CLAUDE_WINDOW_NAME, "id"),
      capturedAtSeconds: fromLine ? limits.captured_at : snapshot?.capturedAt,
      lastCheck,
    });
  };
}

/** Claude Code keeps a CLAUDE_CONFIG_DIR login in a macOS Keychain item named
 * by the first eight hex digits of that exact directory string's SHA-256. */
export function claudeKeychainService(configDirectory) {
  return `Claude Code-credentials-${createHash("sha256").update(configDirectory).digest("hex").slice(0, 8)}`;
}

/** Asks only whether the item exists, never for its secret, so the Keychain
 * shows no access prompt. Returns "present", "absent" or "unknown". */
export async function findKeychainItem(service) {
  const result = await runBoundedCommand(["/usr/bin/security", "find-generic-password", "-s", service],
    { timeoutMs: KEYCHAIN_LOOKUP_TIMEOUT_MS, maxCaptureBytes: 64 * 1024 });
  if (result.kind === "success") return "present";
  return result.kind === "nonzero" && result.code === KEYCHAIN_ITEM_NOT_FOUND ? "absent" : "unknown";
}

function credentialFileState(path) {
  try {
    const metadata = lstatSync(path);
    return metadata.isFile() && metadata.size > 0 ? "present" : "unknown";
  } catch (error) {
    return error?.code === "ENOENT" ? "absent" : "unknown";
  }
}

/** Claude Code's own answer for one profile directory: `claude auth status
 * --json` with the environment a launch on that directory gets. A stored
 * credential can hold no login (Claude Code then says "Not logged in"), and a
 * login past loginExpiresAt, its refresh token's end, cannot be renewed
 * ("Login reached its time limit"); both are signed out (false). Returns
 * undefined when Claude Code gives no readable answer. */
export async function claudeAuthStatus({ configDirectory, environment, nowMs,
  run = runBoundedCommand }) {
  const env = Object.fromEntries(Object.entries(environment)
    .filter(([name]) => !CLAUDE_LAUNCH_ENVIRONMENT_REMOVALS.includes(name)));
  for (const root of CLAUDE_LAUNCH_STATE_ROOTS) env[root] = configDirectory;
  const result = await run(["claude", "auth", "status", "--json"],
    { env, timeoutMs: CLAUDE_AUTH_STATUS_TIMEOUT_MS, maxCaptureBytes: MAX_CLAUDE_AUTH_STATUS_BYTES });
  // Claude Code exits 1 when it is not logged in.
  if (result.kind !== "success" && !(result.kind === "nonzero" && result.code === 1)) return undefined;
  let status;
  try {
    status = JSON.parse(result.stdout);
  } catch {
    return undefined;
  }
  if (typeof status?.loggedIn !== "boolean") return undefined;
  if (!status.loggedIn) return false;
  const expiresAtMs = typeof status.loginExpiresAt === "string" ? Date.parse(status.loginExpiresAt)
    : Number.NaN;
  return !(Number.isFinite(expiresAtMs) && expiresAtMs <= nowMs);
}

/** The stored credential, by the rule the app's login check uses: the
 * profile's credential file or, on macOS, the Keychain item for the directory
 * the backend launches with (its real path). Only a confirmed absence is
 * false; anything unreadable is null. */
async function storedClaudeLogin({ file, launchDirectory, platform, keychainLookup }) {
  if (file === "present") return true;
  if (platform !== "darwin") return file === "absent" ? false : null;
  if (launchDirectory === null) return null;
  const item = await keychainLookup(claudeKeychainService(launchDirectory)).catch(() => "unknown");
  if (item === "present") return true;
  return item === "absent" && file === "absent" ? false : null;
}

/** Whether a launch on this profile directory finds a usable Claude login.
 * A stored credential is not enough, so Claude Code is asked too, and its
 * answer decides. An unreadable store can make Claude Code answer "not logged
 * in" as well, so there only its "logged in" counts; without an answer the
 * stored credential decides (true, or null when unknown). */
function claudeSignInReader({ accountsRoot, platform, keychainLookup, authStatus, environment, nowMs }) {
  return async ({ profileName }) => {
    if (!profileName) return null;
    const directory = join(accountsRoot, profileName);
    const file = credentialFileState(join(directory, CLAUDE_CREDENTIAL_FILE));
    let launchDirectory = null;
    try {
      launchDirectory = realpathSync(directory);
    } catch {
      // Without the launch path only the credential file can answer.
    }
    const stored = await storedClaudeLogin({ file, launchDirectory, platform, keychainLookup });
    if (stored === false || launchDirectory === null) return stored;
    let status;
    try {
      status = await authStatus({ configDirectory: launchDirectory, environment, nowMs });
    } catch {
      return stored;
    }
    if (typeof status !== "boolean") return stored;
    if (stored === true) return status;
    return status ? true : null;
  };
}

function newestBy(entries, field) {
  return entries.filter((entry) => Number.isSafeInteger(entry[field]))
    .sort((left, right) => right[field] - left[field])[0];
}

/** An account past its window keeps working on purchased credits, so the
 * balance explains a full window that does not stop work. */
function codexCredits(credits) {
  if (!credits || typeof credits !== "object") return null;
  const raw = typeof credits.balance === "string" ? credits.balance.trim() : "";
  const balance = raw ? Number(raw) : Number.NaN;
  return { unlimited: credits.unlimited === true,
    balance: Number.isFinite(balance) && balance >= 0 ? balance : null };
}

/** The Codex usage collector's latest App Server snapshot among a login's
 * account IDs; the general "codex" limit is the account's budget. A failed
 * probe keeps the last successful reading and records its own attempt. */
function codexUsageReader({ appRoot, nowMs }) {
  const snapshots = readUsageCheck(appRoot, "codex");
  return ({ referenceIds }) => {
    const { snapshot, lastCheck } = loginCheck(snapshots, referenceIds);
    const general = Array.isArray(snapshot?.rateLimits)
      ? snapshot.rateLimits.find((limit) => limit?.limitId === "codex") : undefined;
    const resets = snapshot?.rateLimitResetsAvailable;
    const reading = { nowMs, observedAtMs: secondsToMs(snapshot?.capturedAt) };
    return usageSummary({
      fiveHour: usageWindow("fiveHour", general?.usedPercent, general?.resetsAt, reading),
      weekly: usageWindow("weekly", general?.usedPercentWeekly, general?.weeklyResetsAt, reading),
      capturedAtSeconds: snapshot?.capturedAt,
      credits: codexCredits(general?.credits),
      usageResetsAvailable: Number.isSafeInteger(resets) && resets >= 0 ? resets : null,
      lastCheck,
    });
  };
}

/** Generations of the logins the backend saw an agent find signed out, newer
 * than any usage reading; anything malformed names none. */
function signedOutLogins(result, providerId) {
  const logins = Array.isArray(result?.signedOut) ? result.signedOut : [];
  return new Set(logins
    .filter((login) => login?.profile?.providerId === providerId &&
      isDureDomainIdV1(login.profile.credentialGeneration))
    .map((login) => login.profile.credentialGeneration));
}

function validProfiles(result, providerId) {
  const profiles = result?.profiles;
  return Array.isArray(profiles) && profiles.every((profile) =>
    profile?.providerId === providerId && isDureDomainIdV1(profile.referenceId) &&
    isDureDomainIdV1(profile.credentialGeneration)) ? profiles : null;
}

/** One entry per registered credential. Client-local account IDs that the
 * backend aliased to one profile directory share its generation, so they are
 * one login; the policy-named ID is offered first. Returns null when the
 * backend result is not a profile list. */
export async function summarizeRegisteredAccounts({ providerId, result, local = false,
  environment = process.env, homeDirectory = homedir(), nowMs = Date.now(),
  platform = process.platform, keychainLookup = findKeychainItem, authStatus = claudeAuthStatus }) {
  const profiles = validProfiles(result, providerId);
  if (!profiles) return null;
  const signedOut = signedOutLogins(result, providerId);
  const names = new Map((Array.isArray(result.policy?.accounts) ? result.policy.accounts : [])
    .filter((account) => typeof account?.name === "string" && account.name.trim())
    .map((account) => [account.profile?.referenceId, account.name.trim()]));
  const appRoot = appRootDirectory(environment, homeDirectory);
  const accountsRoot = join(appRoot, "accounts");
  const profileNames = local ? readLocalProfileNames({ providerId, accountsRoot }) : new Map();
  const readUsage = local ? USAGE_READERS[providerId]?.({ appRoot, homeDirectory, nowMs }) : undefined;
  const readSignIn = local ? SIGN_IN_READERS[providerId]?.({ accountsRoot, platform, keychainLookup,
    authStatus, environment, nowMs }) : undefined;
  const logins = new Map();
  for (const { referenceId, credentialGeneration } of profiles) {
    const ids = logins.get(credentialGeneration) ?? [];
    ids.push(referenceId);
    logins.set(credentialGeneration, ids);
  }
  return Promise.all([...logins].map(async ([credentialGeneration, ids]) => {
    const referenceId = ids.find((id) => names.has(id)) ?? ids[0];
    const profileName = profileNames.get(credentialGeneration) ?? null;
    return {
      referenceId,
      aliasReferenceIds: ids.filter((id) => id !== referenceId),
      credentialGeneration,
      name: names.get(referenceId) ?? null,
      profileName,
      // An agent that found the sign-in expired outranks a stored login
      // that still looks valid on disk.
      signedIn: signedOut.has(credentialGeneration) ? false
        : (await readSignIn?.({ profileName })) ?? null,
      usage: readUsage?.({ profileName, referenceIds: ids }) ?? null,
    };
  }));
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
  claude_usage_not_signed_in: "not signed in",
  // Claude Code renews its own login the next time the account is used.
  claude_usage_login_expired: "login expired",
  claude_usage_login_rejected: "login refused",
  claude_usage_rate_limited: "rate limited",
};

function formatCheckFailure({ checkedAtMs, error }, nowMs) {
  const reason = CHECK_FAILURES[error] ?? (/^[a-z0-9_]{1,80}$/u.test(error) ? error : "error");
  return `check failed ${duration(nowMs - checkedAtMs)} ago (${reason})`;
}

/** The window's rate and, when that rate fills it before it resets, when. */
function formatPace(pace, kind, nowMs) {
  if (!pace) return [];
  const fill = pace.fillsAtMs === null ? []
    : [pace.fillsAtMs > nowMs ? `full in ${duration(pace.fillsAtMs - nowMs)}` : "full by now"];
  return [formatPaceRate(pace, kind), ...fill];
}

/** Lists only the windows the provider currently describes; a provider that
 * reports a weekly window alone has no 5h limit to show. */
function formatUsage(usage, nowMs) {
  if (!usage) return "usage unknown";
  const window = (label, kind, value) => {
    const reset = value.resetsAtMs === null ? "reset time unknown"
      : `resets in ${duration(value.resetsAtMs - nowMs)}`;
    return `${label} ${Math.round(value.usedPercent)}% (${[reset, ...formatPace(value.pace, kind, nowMs)].join(", ")})`;
  };
  const windows = [["5h", "fiveHour", usage.fiveHour], ["weekly", "weekly", usage.weekly],
    ...(usage.modelWeekly ?? []).map((value) => [`weekly ${value.model}`, "modelWeekly", value]),
    ...(usage.otherWindows ?? []).map((value) => [value.name, "other", value])]
    .filter(([, , value]) => value).map(([label, kind, value]) => window(label, kind, value));
  const { credits, usageResetsAvailable, lastCheck } = usage;
  return [...(windows.length ? windows : ["usage unknown"]),
    ...(credits?.unlimited ? ["unlimited credits"] : credits?.balance > 0
      ? [`credits ${credits.balance.toLocaleString("en-US", { maximumFractionDigits: 2 })}`] : []),
    ...(usageResetsAvailable > 0 ? [`usage resets ${usageResetsAvailable}`] : []),
    ...(usage.observedAtMs === null ? [] : [`observed ${duration(nowMs - usage.observedAtMs)} ago`]),
    ...(lastCheck?.error ? [formatCheckFailure(lastCheck, nowMs)] : [])]
    .join(" · ");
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
  const provider = Object.hasOwn(PROVIDERS, providerId) ? PROVIDERS[providerId] : undefined;
  const signedOut = accounts.filter(({ signedIn, profileName }) => signedIn === false && profileName);
  if (!signedOut.length || !provider?.configEnv || !provider.loginCmd) return [];
  const accountsRoot = join(appRootDirectory(environment, homeDirectory), "accounts");
  return ["A signed-out login stops at the provider's sign-in screen. Sign it in on this computer first:",
    ...signedOut.map(({ profileName }) => `  ${provider.configEnv}=` +
      `${shellPath(join(accountsRoot, profileName), homeDirectory)} ${provider.loginCmd}`)];
}

function policyState(policy) {
  if (!policy) return "not configured";
  return `${policy.enabled ? "on" : "off"}, revision ${policy.revision}`;
}

export function formatRegisteredAccounts({ providerId, backend, policy, accounts, local, nowMs = Date.now(),
  environment = process.env, homeDirectory = homedir() }) {
  const lines = [`${providerId} accounts on backend ${backend} (automatic recovery: ${policyState(policy)})`];
  if (accounts.length === 0) lines.push(`  No ${providerId} accounts are registered on this backend.`);
  const idWidth = Math.max(0, ...accounts.map(({ referenceId }) => referenceId.length));
  const labelWidth = Math.max(0, ...accounts.map((account) => accountLabel(account).length));
  for (const account of accounts) {
    lines.push(`  ${account.referenceId.padEnd(idWidth)}  ${accountLabel(account).padEnd(labelWidth)}  ` +
      `${account.signedIn === false ? "signed out · " : ""}${formatUsage(account.usage, nowMs)}`);
    if (account.aliasReferenceIds.length) {
      lines.push(`${" ".repeat(idWidth + 4)}same login, also registered as ${account.aliasReferenceIds.join(", ")}`);
    }
  }
  if (!local) {
    lines.push(`Profile names, usage and local sign-in checks are read from this computer, so they are unknown for remote backend ${backend}.`);
  }
  lines.push(...signInLines({ providerId, accounts, environment, homeDirectory }));
  lines.push("Switch with: dure runs switch-account RUN --account ID. Any ID of one login selects the same credential.");
  lines.push("Use the provider's default login, which needs no registration: dure runs switch-account RUN --account default --confirm-restart");
  lines.push(`Add a login signed in on this backend's host: dure accounts register ${providerId} --dir NAME --backend ${backend} (see dure accounts help)`);
  return lines.join("\n");
}
