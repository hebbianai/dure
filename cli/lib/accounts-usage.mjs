import { agentLines, tokens as total } from "./account-model-use.mjs";
import { cellWidth, fitCells } from "./session-tui-model.mjs";
import { backendCapabilityUnsupported, CAPABILITY_MISSING } from "./backend-request-failure.mjs";
import { isProviderModelSelection } from "./contracts/provider-launch-selection.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";

const CAPABILITY = "account_usage.by_agent.v1";
const COMPARE = "account_usage.by_agent.compare.v1";
const MODELS = "account_usage.by_agent.models.v1";
const sources = { itself: "itself", forks: "its forks", unknown: "unknown" };
const short = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });
const count = (n) => Number.isSafeInteger(n) && n >= 0;
const validAgent = (id, name) => id === null ? name === null : isDureDomainIdV1(id) &&
  typeof name === "string" && !/\p{Cc}/u.test(name);

function breakdownOf(row) {
  const parts = {};
  for (const key of Object.keys(sources)) {
    const { calls, input, cached, cacheWrite, output } = row.breakdown?.[key] ?? {};
    if (![calls, input, cached, output].every(count) ||
        !(row.cacheWrite === null ? cacheWrite === null : count(cacheWrite))) return null;
    parts[key] = { calls, input, cached, cacheWrite, output };
  }
  for (const field of Object.keys(parts.itself)) {
    if (row[field] !== null && parts.itself[field] + parts.forks[field] + parts.unknown[field] !== row[field]) return null;
  }
  return parts;
}

// Project only the fields this command can show, including for JSON.
function usageRow(row, provider, account) {
  const { providerId, accountId, agentId, agentName, calls, input, cached, cacheWrite,
    output, firstAtMs, lastAtMs, uncertain } = row ?? {};
  if (!["claude", "codex"].includes(providerId) || (provider && providerId !== provider) ||
      (account && accountId !== account) || !(accountId === null || isDureDomainIdV1(accountId)) ||
      !validAgent(agentId, agentName) ||
      ![calls, input, cached, output, firstAtMs, lastAtMs].every(count) || firstAtMs > lastAtMs ||
      !(cacheWrite === null || count(cacheWrite)) || typeof uncertain !== "boolean") return null;
  const breakdown = row.breakdown === undefined ? undefined : breakdownOf(row);
  if (breakdown === null) return null;
  return { providerId, accountId, agentId, agentName, calls, input, cached, cacheWrite, output,
    firstAtMs, lastAtMs, uncertain, breakdown };
}

function agentsOf(raw, providerId) {
  if (!Array.isArray(raw)) return null;
  const agents = [];
  const ids = new Set();
  const totals = new Map();
  for (const rawAgent of raw) {
    const { agentId, agentName, loginCount, uncertain, models: list } = rawAgent ?? {};
    if (!validAgent(agentId, agentName) || ids.has(agentId) || !count(loginCount) ||
        typeof uncertain !== "boolean" || !Array.isArray(list) || !list.length) return null;
    ids.add(agentId);
    const models = [];
    const seen = new Set();
    for (const entry of list) {
      const { providerId: source, model, modelTokens, calls, input, cached, cacheWrite, output } = entry ?? {};
      if (!["claude", "codex"].includes(source) || (providerId && source !== providerId) ||
          !(model === null ? modelTokens === null :
            isProviderModelSelection(model) && count(modelTokens)) ||
          ![calls, input, cached, output].every(count) || !(cacheWrite === null || count(cacheWrite))) return null;
      const breakdown = entry.breakdown && breakdownOf(entry);
      const key = JSON.stringify([source, model]);
      if (!breakdown || seen.has(key)) return null;
      seen.add(key);
      const row = { providerId: source, model, modelTokens, calls, input, cached, cacheWrite, output, breakdown };
      if (model !== null) {
        const sum = totals.get(key) ?? { reported: modelTokens, measured: 0 };
        if (sum.reported !== modelTokens) return null;
        sum.measured += total(row);
        totals.set(key, sum);
      }
      models.push(row);
    }
    agents.push({ agentId, agentName, loginCount, uncertain, models });
  }
  for (const { reported, measured } of totals.values()) if (reported !== measured) return null;
  return agents;
}

function table(pairs, index, complete) {
  const cells = [{ label: "AGENT", mark: "", figures: ["CALLS", "INPUT", "CACHED", "OUTPUT"] }];
  const add = (label, row) => cells.push({
    label, mark: row?.uncertain ? " ?" : "",
    figures: ["calls", "input", "cached", "output"].map((key) => row ? short.format(row[key]) : complete ? "0" : "—"),
  });
  for (const pair of pairs) {
    const row = pair[index];
    const name = (row ?? pair[1 - index]).agentName ?? "Unknown agent";
    add(name, row);
    if (row?.breakdown?.forks.calls || row?.breakdown?.unknown.calls) {
      for (const [key, label] of Object.entries(sources)) add("  " + label, row.breakdown[key]);
    }
  }
  const widths = cells[0].figures.map((_, i) => Math.max(...cells.map(({ figures }) => cellWidth(figures[i]))));
  const nameWidth = Math.min(80 - 8 - widths.reduce((a, b) => a + b),
    Math.max(...cells.map(({ label, mark }) => cellWidth(label) + mark.length)));
  return cells.map(({ label, mark, figures }) => {
    const name = mark ? fitCells(label, nameWidth - mark.length).trimEnd() + mark : label;
    return [fitCells(name, nameWidth), ...figures.map((cell, i) => cell.padStart(widths[i]))].join("  ");
  });
}

function loginLines(windows, complete, previous, hours, backend) {
  const lines = [];
  const groups = new Map();
  for (const [index, entries] of windows.entries()) {
    for (const row of entries) {
      const title = `${row.providerId} · ${row.accountId ?? "Unknown account"}`;
      if (!groups.has(title)) groups.set(title, new Map());
      const agents = groups.get(title);
      if (!agents.has(row.agentId)) agents.set(row.agentId, []);
      agents.get(row.agentId)[index] = row;
    }
  }
  for (const [title, agents] of groups) {
    const heading = (period) => {
      const suffix = ` · ${period} ${hours}h`;
      return fitCells(`${title} on ${backend}`, 80 - cellWidth(suffix)).trimEnd() + suffix;
    };
    lines.push(heading("last"), ...table(agents.values(), 0, complete), "");
    if (previous) lines.push(heading("previous"), ...table(agents.values(), 1, previous.complete), "");
  }
  return lines;
}

function formatUsage(rows, hours, backend, providerId, result, legacy, olderModels) {
  const { complete, resumable, unknownAccountCalls, previous } = result;
  const windows = previous ? [rows, previous.rows] : [rows];
  const lines = result.agents ? agentLines(result, hours, backend) : loginLines(windows, complete, previous, hours, backend);
  if (olderModels && !legacy && hasRows(result)) lines.push("Grouping by agent and model needs a newer backend.");
  if (legacy) lines.push("The usage split and comparison need a newer backend.");
  if (previous && !previous.complete) lines.push(`The previous ${hours}h could not be read completely.`);
  if (previous?.unknownAccountCalls) {
    const n = previous.unknownAccountCalls;
    lines.push(`Previous ${hours}h omitted ${n} ${n === 1 ? "call" : "calls"} with an unknown login.`);
  }
  const omitted = unknownAccountCalls > 0
    ? `Left out ${unknownAccountCalls} ${unknownAccountCalls === 1 ? "call" : "calls"} with an unknown login.`
    : "";
  if (!previous && !rows.length && complete && omitted) {
    return [...lines, `No usage is known to be this account's in the last ${hours}h. ${omitted}`].join("\n");
  }
  if (!complete) {
    // Asking again goes on only with a scan that can resume.
    const smaller = [hours > 1 && "a shorter span with --hours N", !providerId && "one provider at a time"].filter(Boolean);
    lines.push((rows.length || omitted ? "Some logs could not be read completely." : "Usage could not be read completely.") +
      (resumable ? " Try again." : smaller.length ? ` Try ${smaller.join(" or ")}.` : ""));
  } else if (!rows.length) {
    lines.push(`No usage found on ${backend} in the last ${hours}h.`);
  }
  if (windows.some((entries) => entries.some((row) => row.uncertain))) lines.push("? marks uncertain attribution.");
  if (omitted) lines.push(omitted);
  lines.push("Not counted: deleted logs and work on other computers.");
  return lines.join("\n");
}

function windowOf(result, providerId, accountId, models) {
  // Older hosts can return complete figures without the continuation flag.
  const { complete, resumable = false, fromMs, toMs } = result ?? {};
  const unknownAccountCalls = accountId ? result?.unknownAccountCalls : undefined;
  const rows = Array.isArray(result?.rows) && result.rows.map((row) => usageRow(row, providerId, accountId));
  if (typeof complete !== "boolean" || typeof resumable !== "boolean" ||
      (complete && resumable) || !count(fromMs) || !count(toMs) || fromMs > toMs ||
      (unknownAccountCalls !== undefined && !count(unknownAccountCalls)) || !rows || rows.includes(null)) return null;
  const agents = models ? agentsOf(result.agents, providerId) : undefined;
  if (agents === null) return null;
  return { fromMs, toMs, complete, resumable, rows, unknownAccountCalls, agents };
}

function snapshot(result, providerId, accountId, compare, models) {
  if (result?.schemaVersion !== 1) return null;
  const current = windowOf(result, providerId, accountId, models);
  if (!current || !compare) return current;
  const previous = windowOf(result.previous, providerId, accountId, models);
  if (!previous || previous.toMs !== current.fromMs - 1 ||
      current.fromMs - previous.fromMs !== current.toMs - current.fromMs) return null;
  return { ...current, previous };
}

function hasRows(result) {
  return result.rows.length || result.previous?.rows.length;
}

function omittedCalls(result) {
  return (result.unknownAccountCalls ?? 0) + (result.previous?.unknownAccountCalls ?? 0);
}

export async function showUsage({ providerId, accountId, hours, compare, json }, { backend, requestBackend, output, refuse, now, sleep }) {
  const unsupported = backendCapabilityUnsupported(backend, CAPABILITY, "show usage by agent");
  if (unsupported) return refuse(unsupported);
  let extended = backend.profile.expected.capabilities.includes(COMPARE);
  let models = extended && !accountId && backend.profile.expected.capabilities.includes(MODELS);
  const deadline = now() + 30_000;
  let best;
  for (;;) {
    const remaining = Math.max(1, deadline - now());
    const deadlineMs = Math.min(backend.transportOptions?.deadlineMs ?? remaining, remaining);
    const requiredCapabilities = [CAPABILITY];
    if (extended) requiredCapabilities.push(COMPARE);
    if (models) requiredCapabilities.push(MODELS);
    const request = {
      operation: "account_usage.by_agent", requiredCapabilities,
      body: { schemaVersion: 1, hours, ...(providerId && { providerId }), ...(accountId && { accountId }),
        ...(extended && compare && { compare: true }) },
    };
    let response;
    try {
      response = await requestBackend(backend.profile, request, {
        ...backend.transportOptions, deadlineMs, maxResponseBytes: 2 * 1024 * 1024,
      });
    } catch (error) {
      if (!best && extended && CAPABILITY_MISSING.has(error?.code)) {
        if (models) models = false;
        else extended = false;
        continue;
      }
      if (best && error?.code === "backend_transport_timeout") break;
      throw error;
    }
    const next = snapshot(response.result, providerId, accountId, extended && compare, models);
    if (!next) return refuse({ code: "backend_transport_malformed_response", message: "The backend returned invalid usage figures." });
    // Each response covers the whole window so far. A busy cache can
    // return no rows while an earlier request already found calls.
    const resume = next.resumable || next.previous?.resumable;
    if (!best || !resume || hasRows(next) || (!hasRows(best) && omittedCalls(next) > omittedCalls(best))) best = next;
    if (!resume || now() + 4_000 >= deadline) break;
    await sleep(100);
  }
  const { rows } = best;
  for (const entries of [rows, best.previous?.rows]) entries?.sort((a, b) => a.providerId.localeCompare(b.providerId) ||
    (a.accountId ?? "").localeCompare(b.accountId ?? "") || total(b) - total(a) || b.calls - a.calls);
  output(json ? JSON.stringify({ schemaVersion: 1, kind: "dure.accounts.usage", backend: backend.profile.id,
    ...best })
    : formatUsage(rows, hours, backend.profile.id, providerId, best, !extended && (compare || rows.length), !accountId && !models));
  return true;
}

export function usageGuidance({ code, remoteCode }, { accountId }, profile) {
  if (CAPABILITY_MISSING.has(code) || code === "backend_capability_unsupported" || remoteCode === "backend_operation_unsupported") {
    return `Backend ${profile.id} predates dure accounts usage. Update the backend to see usage by agent.`;
  }
  if (remoteCode === "provider_account_not_found") return `Backend ${profile.id} has no account named ${accountId}.`;
}
