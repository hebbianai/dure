// The client side of a backend's `agent_recovery.waits` answer: every Agent its
// recovery continues by itself, once the usage limit that stopped it resets or
// after a passing fault cut its answer off, and every terminal Agent a limit
// stopped that nothing continues.
// The backend's recovery record owns each wait; reading the list never
// starts, stops or resends anything.
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { formatDuration } from "./hub-run-records.mjs";
import { namingProjection } from "./session-naming.mjs";

export const RECOVERY_WAITS_OPERATION = "agent_recovery.waits";
export const RECOVERY_WAITS_CAPABILITY = "account_recovery.waits.v1";
export const RECOVERY_WAITS_BODY = Object.freeze({ schemaVersion: 1 });

const WAIT_KEYS = ["agentId", "attemptId", "resumeAtMs"];

/** A backend's list, or null when any entry is not exactly a wait. */
function parseRecoveryWaits(value) {
  if (!Array.isArray(value)) return null;
  const waits = [];
  for (const wait of value) {
    if (
      wait === null || typeof wait !== "object" || Array.isArray(wait) ||
      Object.keys(wait).length !== WAIT_KEYS.length ||
      !WAIT_KEYS.every((key) => Object.hasOwn(wait, key)) ||
      !isDureDomainIdV1(wait.agentId) || !isDureDomainIdV1(wait.attemptId) ||
      !Number.isSafeInteger(wait.resumeAtMs) || wait.resumeAtMs < 0
    ) return null;
    waits.push({ agentId: wait.agentId, attemptId: wait.attemptId, resumeAtMs: wait.resumeAtMs });
  }
  return waits;
}

const text = (value) => typeof value === "string" && value.length > 0 && value.length <= 256;

/** The stops of a backend's `limitsReached`. An entry without its shape is
 * left out on its own; `models` is null from backends that predate it. */
function parseLimitsReached(value) {
  return (Array.isArray(value) ? value : []).flatMap((entry) =>
    text(entry?.terminalEpoch) && text(entry.attentionId) && Number.isSafeInteger(entry.resetsAtMs) && entry.resetsAtMs > 0
      ? [{ terminalEpoch: entry.terminalEpoch, attentionId: entry.attentionId,
        models: text(entry.models) ? entry.models : null, resetsAtMs: entry.resetsAtMs }]
      : []);
}

/** Open Antigravity usage-limit menus whose reset time the backend knows
 * (`agent_recovery.waits`'s `limitMenus`), even when no error attention fired. */
function parseLimitMenus(value) {
  return (Array.isArray(value) ? value : []).flatMap((entry) =>
    text(entry?.terminalEpoch) &&
    Number.isSafeInteger(entry.sinceUnixMs) && entry.sinceUnixMs > 0 &&
    Number.isSafeInteger(entry.resetsAtMs) && entry.resetsAtMs > 0
      ? [{ terminalEpoch: entry.terminalEpoch, sinceUnixMs: entry.sinceUnixMs, resetsAtMs: entry.resetsAtMs }]
      : []);
}

/** One backend's waits and the limits nothing continues ({waits, limits}), or null when it cannot say: no backend, a profile
 * that does not declare the list (a backend that predates it is refused
 * before any request), or a request or response that failed. */
export async function readRecoveryWaits(backend, {
  requestBackend = performBackendProfileRequest,
  deadlineMs,
  signal,
} = {}) {
  const profile = backend?.profile;
  if (!profile || backend.error ||
      !profile.expected?.capabilities?.includes(RECOVERY_WAITS_CAPABILITY)) return null;
  try {
    const response = await requestBackend(profile, {
      operation: RECOVERY_WAITS_OPERATION,
      body: RECOVERY_WAITS_BODY,
      requiredCapabilities: [RECOVERY_WAITS_CAPABILITY],
    }, {
      ...backend.transportOptions,
      ...(deadlineMs === undefined ? {} : { deadlineMs }),
      ...(signal ? { signal } : {}),
    });
    const waits = parseRecoveryWaits(response?.result?.waits);
    return waits && {
      waits,
      limits: parseLimitsReached(response.result.limitsReached),
      waitedLimits: parseLimitsReached(response.result.waitedLimits),
      limitMenus: parseLimitMenus(response.result.limitMenus),
    };
  } catch {
    return null;
  }
}

/** When the usage limit stopping `session` resets, from `session`'s own
 * attached fields or an `agent_recovery.waits` answer (`limitMenus`, `limits`,
 * `waitedLimits`, or `waits`), or null when unknown. */
export function sessionLimitResetMs(session, answer = null) {
  const epoch = session?.runtime?.agentRuntimeState?.terminalEpoch ?? session?.runtime?.generation?.terminalEpoch;
  const since = session?.runtime?.agentRuntimeState?.limitMenuSinceMs;
  if (epoch && answer?.limitMenus?.length) {
    const exact = since != null
      ? answer.limitMenus.find((entry) => entry.terminalEpoch === epoch && entry.sinceUnixMs === since)
      : null;
    if (exact) return exact.resetsAtMs;
    const byEpoch = answer.limitMenus.filter((entry) => entry.terminalEpoch === epoch);
    if (byEpoch.length === 1) return byEpoch[0].resetsAtMs;
  }
  const attached = session?.limitStop?.resetsAtMs;
  if (Number.isSafeInteger(attached) && attached > 0) return attached;
  const fromLimits = sessionLimitStop(session, answer?.limits)?.resetsAtMs;
  if (Number.isSafeInteger(fromLimits) && fromLimits > 0) return fromLimits;
  const fromWaited = sessionLimitStop(session, answer?.waitedLimits)?.resetsAtMs;
  if (Number.isSafeInteger(fromWaited) && fromWaited > 0) return fromWaited;
  if (epoch) {
    const byEpoch = [...(answer?.limits ?? []), ...(answer?.waitedLimits ?? [])]
      .filter((entry) => entry.terminalEpoch === epoch);
    if (byEpoch.length === 1) return byEpoch[0].resetsAtMs;
  }
  const wait = session?.recoveryWaits?.[0] ??
    answer?.waits?.find((entry) =>
      namingProjection(session ?? {}).agents.some((agent) => agent.id === entry.agentId));
  return Number.isSafeInteger(wait?.resumeAtMs) && wait.resumeAtMs > 0 ? wait.resumeAtMs : null;
}

/** The usage limit a listed Session's Agent is stopped at that nothing
 * continues by itself: when it resets, and the model or group of models whose
 * limit it is, null where every model's is or nothing says. A Chat row says it
 * itself; a terminal's is the one of `limits` for its Host's open error. */
export function sessionLimitStop(session, limits) {
  const { chatRuntime: chat, runtime } = session;
  const shown = runtime?.agentRuntimeState;
  if (chat) return chat.limitResetsAtMs ? { models: chat.limitModels ?? null, resetsAtMs: chat.limitResetsAtMs } : null;
  const limit = shown?.attentionId && limits?.find((one) =>
    one.attentionId === shown.attentionId && one.terminalEpoch === shown.terminalEpoch);
  return limit ? { models: limit.models, resetsAtMs: limit.resetsAtMs } : null;
}

/** The CONTINUES column of a listed Session: when recovery continues its
 * waiting Agents, measured against the same observation as IDLE. A row that
 * names Agents its backend could not report on is unknown; a wait whose time
 * has come is due. A row stopped at its provider's limit that recovery does not
 * continue says no, which limit, and when it resets, since the reset alone
 * starts nothing. */
export function continuesColumn(session) {
  const waits = session.recoveryWaits;
  if (waits === null) return namingProjection(session).agents.length > 0 ? "unknown" : "-";
  const { observedAtMs } = session.liveness;
  if (waits?.length) {
    return waits.map(({ resumeAtMs }) =>
      resumeAtMs > observedAtMs ? `in ${formatDuration(resumeAtMs - observedAtMs)}` : "due").join(",");
  }
  const stop = waits && session.limitStop;
  if (!stop) return "-";
  const limit = stop.models ? `${stop.models} limit` : "limit";
  return stop.resetsAtMs > observedAtMs
    ? `no, ${limit} resets in ${formatDuration(stop.resetsAtMs - observedAtMs)}`
    : `no, ${limit} has reset`;
}
