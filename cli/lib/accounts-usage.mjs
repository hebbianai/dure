import { cellWidth, fitCells } from "./session-tui-model.mjs";
import { backendCapabilityUnsupported, CAPABILITY_MISSING } from "./backend-request-failure.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";

const CAPABILITY = "account_usage.by_agent.v1";
const short = new Intl.NumberFormat("en", { notation: "compact", maximumFractionDigits: 1 });
const count = (n) => Number.isSafeInteger(n) && n >= 0;
const total = (row) => row.input + row.cached + (row.cacheWrite ?? 0) + row.output;

// Project only the fields this command can show, including for JSON.
function usageRow(row, provider, account) {
  const { providerId, accountId, agentId, agentName, calls, input, cached, cacheWrite,
    output, firstAtMs, lastAtMs, uncertain } = row ?? {};
  if (!["claude", "codex"].includes(providerId) || (provider && providerId !== provider) ||
      (account && accountId !== account) || !(accountId === null || isDureDomainIdV1(accountId)) ||
      !(agentId === null ? agentName === null : isDureDomainIdV1(agentId) &&
        typeof agentName === "string" && !/\p{Cc}/u.test(agentName)) ||
      ![calls, input, cached, output, firstAtMs, lastAtMs].every(count) || firstAtMs > lastAtMs ||
      !(cacheWrite === null || count(cacheWrite)) || typeof uncertain !== "boolean") return null;
  return { providerId, accountId, agentId, agentName, calls, input, cached, cacheWrite, output,
    firstAtMs, lastAtMs, uncertain };
}

function table(rows) {
  const cells = [["AGENT", "CALLS", "INPUT", "CACHED", "OUTPUT"], ...rows.map((row) =>
    [(row.agentName ?? "Unknown agent") + (row.uncertain ? " ?" : ""),
      ...[row.calls, row.input, row.cached, row.output].map(short.format)])];
  const widths = cells[0].map((_, i) => Math.max(...cells.map((line) => cellWidth(line[i]))));
  return cells.map((line) => line.map((cell, i) => i ? cell.padStart(widths[i]) : fitCells(cell, widths[i])).join("  "));
}

function formatUsage(rows, hours, backend, providerId, { complete, resumable, unknownAccountCalls }) {
  const lines = [];
  const groups = new Map();
  for (const row of rows) {
    const title = `${row.providerId} · ${row.accountId ?? "Unknown account"}`;
    if (!groups.has(title)) groups.set(title, []);
    groups.get(title).push(row);
  }
  for (const [title, entries] of groups) {
    lines.push(`${title} on ${backend} · last ${hours}h`, ...table(entries), "");
  }
  const omitted = unknownAccountCalls > 0
    ? `Left out ${unknownAccountCalls} ${unknownAccountCalls === 1 ? "call" : "calls"} with an unknown login.`
    : "";
  if (!rows.length && complete && omitted) {
    return `No usage is known to be this account's in the last ${hours}h. ${omitted}`;
  }
  if (!complete) {
    // Asking again goes on only with a scan that can resume.
    const smaller = [hours > 1 && "a shorter span with --hours N", !providerId && "one provider at a time"].filter(Boolean);
    lines.push((rows.length || omitted ? "Some logs could not be read completely." : "Usage could not be read completely.") +
      (resumable ? " Try again." : smaller.length ? ` Try ${smaller.join(" or ")}.` : ""));
  } else if (!rows.length) {
    lines.push(`No usage found on ${backend} in the last ${hours}h.`);
  }
  if (rows.some((row) => row.uncertain)) lines.push("? marks uncertain attribution.");
  if (omitted) lines.push(omitted);
  lines.push("Not counted: deleted logs and work on other computers.");
  return lines.join("\n");
}

function snapshot(result, providerId, accountId) {
  // Older hosts can return complete figures without the continuation flag.
  const { complete, resumable = false, fromMs, toMs } = result ?? {};
  const unknownAccountCalls = accountId ? result?.unknownAccountCalls : undefined;
  const rows = Array.isArray(result?.rows) && result.rows.map((row) => usageRow(row, providerId, accountId));
  if (result?.schemaVersion !== 1 || typeof complete !== "boolean" || typeof resumable !== "boolean" ||
      (complete && resumable) || !count(fromMs) || !count(toMs) || fromMs > toMs ||
      (unknownAccountCalls !== undefined && !count(unknownAccountCalls)) || !rows || rows.includes(null)) return null;
  return { fromMs, toMs, complete, resumable, rows, unknownAccountCalls };
}

export async function showUsage({ providerId, accountId, hours, json }, { backend, requestBackend, output, refuse, now, sleep }) {
  const unsupported = backendCapabilityUnsupported(backend, CAPABILITY, "show usage by agent");
  if (unsupported) return refuse(unsupported);
  const request = {
    operation: "account_usage.by_agent", requiredCapabilities: [CAPABILITY],
    body: { schemaVersion: 1, hours, ...(providerId && { providerId }), ...(accountId && { accountId }) },
  };
  const deadline = now() + 30_000;
  let best;
  for (;;) {
    const remaining = Math.max(1, deadline - now());
    const deadlineMs = Math.min(backend.transportOptions?.deadlineMs ?? remaining, remaining);
    let response;
    try {
      response = await requestBackend(backend.profile, request, { ...backend.transportOptions, deadlineMs });
    } catch (error) {
      if (best && error?.code === "backend_transport_timeout") break;
      throw error;
    }
    const next = snapshot(response.result, providerId, accountId);
    if (!next) return refuse({ code: "backend_transport_malformed_response", message: "The backend returned invalid usage figures." });
    // Each response covers the whole window so far. A busy cache can
    // return no rows while an earlier request already found calls.
    if (!best?.rows.length || next.rows.length || !next.resumable) best = next;
    if (!next.resumable || now() + 4_000 >= deadline) break;
    await sleep(100);
  }
  const { rows } = best;
  rows.sort((a, b) => a.providerId.localeCompare(b.providerId) ||
    (a.accountId ?? "").localeCompare(b.accountId ?? "") || total(b) - total(a) || b.calls - a.calls);
  output(json ? JSON.stringify({ schemaVersion: 1, kind: "dure.accounts.usage", backend: backend.profile.id,
    ...best })
    : formatUsage(rows, hours, backend.profile.id, providerId, best));
  return true;
}

export function usageGuidance({ code, remoteCode }, { accountId }, profile) {
  if (CAPABILITY_MISSING.has(code) || code === "backend_capability_unsupported" || remoteCode === "backend_operation_unsupported") {
    return `Backend ${profile.id} predates dure accounts usage. Update the backend to see usage by agent.`;
  }
  if (remoteCode === "provider_account_not_found") return `Backend ${profile.id} has no account named ${accountId}.`;
}
