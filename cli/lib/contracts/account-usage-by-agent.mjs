import { isDureDomainIdV1 } from "./protocol-identity.mjs";
import { isProviderModelSelection } from "./provider-launch-selection.mjs";

export const ACCOUNT_USAGE_BY_AGENT_OPERATION = "account_usage.by_agent";
export const ACCOUNT_USAGE_BY_AGENT_CAPABILITY = "account_usage.by_agent.v1";
export const ACCOUNT_USAGE_BY_AGENT_COMPARE_CAPABILITY =
  "account_usage.by_agent.compare.v1";
export const ACCOUNT_USAGE_BY_AGENT_MODELS_CAPABILITY =
  "account_usage.by_agent.models.v1";

const ACCOUNT_USAGE_BY_AGENT_PROVIDERS = Object.freeze([
  "claude",
  "codex",
]);

export const ACCOUNT_USAGE_BY_AGENT_MIN_HOURS = 1;
export const ACCOUNT_USAGE_BY_AGENT_MAX_HOURS = 720;

const SOURCE_KEYS = Object.freeze(["itself", "forks", "unknown"]);

const isNonNegativeInt = (value) => Number.isSafeInteger(value) && value >= 0;

const isValidProvider = (value) =>
  typeof value === "string" && ACCOUNT_USAGE_BY_AGENT_PROVIDERS.includes(value);

const isValidAgentIdentity = (id, name) =>
  id === null
    ? name === null
    : isDureDomainIdV1(id) && typeof name === "string" && !/\p{Cc}/u.test(name);

/** Sum non-overlapping recorded tokens for a usage totals record. */
export function accountUsageTokens(row) {
  return row.input + row.cached + (row.cacheWrite ?? 0) + row.output;
}

/** Agent's share of all recorded tokens for a known provider+model in a complete window. */
export function accountUsageModelShare(model, complete) {
  if (!complete || !model?.model || !model.modelTokens) return null;
  return accountUsageTokens(model) / model.modelTokens;
}

/** Forks' share of an agent's recorded tokens for a known model when attribution has no unknown calls. */
export function accountUsageForkShare(model, complete) {
  if (!complete || !model?.model || model.breakdown.unknown.calls) return null;
  const all = accountUsageTokens(model);
  return all ? accountUsageTokens(model.breakdown.forks) / all : null;
}

function parseBreakdown(row) {
  const parts = {};
  for (const key of SOURCE_KEYS) {
    const { calls, input, cached, cacheWrite, output } =
      row.breakdown?.[key] ?? {};
    if (
      ![calls, input, cached, output].every(isNonNegativeInt) ||
      !(row.cacheWrite === null ? cacheWrite === null : isNonNegativeInt(cacheWrite))
    ) {
      return null;
    }
    parts[key] = { calls, input, cached, cacheWrite, output };
  }
  for (const field of Object.keys(parts.itself)) {
    if (
      row[field] !== null &&
      parts.itself[field] + parts.forks[field] + parts.unknown[field] !== row[field]
    ) {
      return null;
    }
  }
  return parts;
}

function parseUsageRow(row, providerId, accountId) {
  const {
    providerId: rowProvider,
    accountId: rowAccount,
    agentId,
    agentName,
    calls,
    input,
    cached,
    cacheWrite,
    output,
    firstAtMs,
    lastAtMs,
    uncertain,
  } = row ?? {};
  if (
    !isValidProvider(rowProvider) ||
    (providerId && rowProvider !== providerId) ||
    (accountId && rowAccount !== accountId) ||
    !(rowAccount === null || isDureDomainIdV1(rowAccount)) ||
    !isValidAgentIdentity(agentId, agentName) ||
    ![calls, input, cached, output, firstAtMs, lastAtMs].every(isNonNegativeInt) ||
    firstAtMs > lastAtMs ||
    !(cacheWrite === null || isNonNegativeInt(cacheWrite)) ||
    typeof uncertain !== "boolean"
  ) {
    return null;
  }
  const breakdown =
    row.breakdown === undefined ? undefined : parseBreakdown(row);
  if (breakdown === null) return null;
  return {
    providerId: rowProvider,
    accountId: rowAccount,
    agentId,
    agentName,
    calls,
    input,
    cached,
    cacheWrite,
    output,
    firstAtMs,
    lastAtMs,
    uncertain,
    breakdown,
  };
}

// Observed input sizes for the same set of paired calls. No names or
// conversation identifiers pass through from the host.
function parseCompaction(raw) {
  const { count, paired, medianBeforeTokens, medianAfterTokens, intervals, medianIntervalMs } = raw ?? {};
  const measured = (value, samples) => samples ? isNonNegativeInt(value) : value === null;
  if (![count, paired, intervals].every(isNonNegativeInt) ||
      !count || paired > count || intervals >= count ||
      !measured(medianBeforeTokens, paired) || !measured(medianAfterTokens, paired) ||
      !measured(medianIntervalMs, intervals)) return null;
  return { count, paired, medianBeforeTokens, medianAfterTokens, intervals, medianIntervalMs };
}

function parseUsageAgents(raw, providerId) {
  if (!Array.isArray(raw)) return null;
  const agents = [];
  const ids = new Set();
  const totals = new Map();
  for (const rawAgent of raw) {
    const {
      agentId,
      agentName,
      loginCount,
      uncertain,
      models: list,
    } = rawAgent ?? {};
    if (
      !isValidAgentIdentity(agentId, agentName) ||
      ids.has(agentId) ||
      !isNonNegativeInt(loginCount) ||
      typeof uncertain !== "boolean" ||
      !Array.isArray(list) ||
      !list.length
    ) {
      return null;
    }
    ids.add(agentId);
    const models = [];
    const seen = new Set();
    for (const entry of list) {
      const {
        providerId: source,
        model,
        modelTokens,
        calls,
        input,
        cached,
        cacheWrite,
        output,
      } = entry ?? {};
      if (
        !isValidProvider(source) ||
        (providerId && source !== providerId) ||
        !(
          model === null
            ? modelTokens === null
            : isProviderModelSelection(model) && isNonNegativeInt(modelTokens)
        ) ||
        ![calls, input, cached, output].every(isNonNegativeInt) ||
        !(cacheWrite === null || isNonNegativeInt(cacheWrite))
      ) {
        return null;
      }
      const breakdown = entry.breakdown && parseBreakdown(entry);
      const key = JSON.stringify([source, model]);
      if (!breakdown || seen.has(key)) return null;
      seen.add(key);
      const row = {
        providerId: source,
        model,
        modelTokens,
        calls,
        input,
        cached,
        cacheWrite,
        output,
        breakdown,
      };
      // A host with a different summary format still has usable totals.
      if (agentId && model && entry.compaction !== undefined) {
        const compaction = parseCompaction(entry.compaction);
        if (compaction) row.compaction = compaction;
      }
      if (model !== null) {
        const sum = totals.get(key) ?? { reported: modelTokens, measured: 0 };
        if (sum.reported !== modelTokens) return null;
        sum.measured += accountUsageTokens(row);
        totals.set(key, sum);
      }
      models.push(row);
    }
    agents.push({ agentId, agentName, loginCount, uncertain, models });
  }
  for (const { reported, measured } of totals.values()) {
    if (reported !== measured) return null;
  }
  return agents;
}

function parseWindow(result, providerId, accountId, modelsMode) {
  // Older hosts can return complete figures without the continuation flag.
  const { complete, resumable = false, fromMs, toMs } = result ?? {};
  const unknownAccountCalls = accountId ? result?.unknownAccountCalls : undefined;
  const rows =
    Array.isArray(result?.rows) &&
    result.rows.map((row) => parseUsageRow(row, providerId, accountId));
  if (
    typeof complete !== "boolean" ||
    typeof resumable !== "boolean" ||
    (complete && resumable) ||
    !isNonNegativeInt(fromMs) ||
    !isNonNegativeInt(toMs) ||
    fromMs > toMs ||
    (unknownAccountCalls !== undefined && !isNonNegativeInt(unknownAccountCalls)) ||
    !rows ||
    rows.includes(null)
  ) {
    return null;
  }
  let agents;
  if (modelsMode === "required") {
    agents = parseUsageAgents(result.agents, providerId);
  } else if (modelsMode === "optional" && result.agents !== undefined) {
    agents = parseUsageAgents(result.agents, providerId);
  }
  if (agents === null) return null;
  return {
    fromMs,
    toMs,
    complete,
    resumable,
    rows,
    unknownAccountCalls,
    agents,
  };
}

/**
 * Validate and normalize an `account_usage.by_agent` response payload.
 *
 * `models` controls how `agents` is checked:
 * - `true` / `"required"`: `agents` must be present and valid.
 * - `"optional"`: `agents` is validated when present, and both windows must
 *   agree on its presence when `compare` is true.
 * - `false` / `"none"`: `agents` is ignored and omitted.
 */
export function parseAccountUsageByAgentSnapshot(
  result,
  { providerId, accountId, compare = false, models = false } = {},
) {
  if (result?.schemaVersion !== 1) return null;
  const modelsMode =
    models === true || models === "required"
      ? "required"
      : models === "optional"
        ? "optional"
        : "none";
  const current = parseWindow(result, providerId, accountId, modelsMode);
  if (!current || !compare) return current;
  const previous = parseWindow(
    result.previous,
    providerId,
    accountId,
    modelsMode === "optional"
      ? current.agents !== undefined
        ? "required"
        : "none"
      : modelsMode,
  );
  if (
    !previous ||
    (modelsMode === "optional" &&
      current.agents === undefined &&
      result.previous?.agents !== undefined) ||
    previous.toMs !== current.fromMs - 1 ||
    current.fromMs - previous.fromMs !== current.toMs - current.fromMs
  ) {
    return null;
  }
  return { ...current, previous };
}

export function hasAccountUsageRows(result) {
  return Boolean(result.rows.length || result.previous?.rows.length);
}

export function omittedAccountUsageCalls(result) {
  return (
    (result.unknownAccountCalls ?? 0) +
    (result.previous?.unknownAccountCalls ?? 0)
  );
}
