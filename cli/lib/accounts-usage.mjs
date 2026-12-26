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

function formatUsage(rows, hours, backend, complete, unknownAccountCalls) {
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
  if (!rows.length) {
    lines.push(complete ? `No usage found on ${backend} in the last ${hours}h.`
      : "Usage could not be read completely. Try again.");
  } else if (!complete) {
    lines.push("Some logs could not be read completely.");
  }
  if (rows.some((row) => row.uncertain)) lines.push("? marks uncertain attribution.");
  if (unknownAccountCalls !== undefined) {
    lines.push(`Left out ${unknownAccountCalls} ${unknownAccountCalls === 1 ? "call" : "calls"} with an unknown login.`);
  }
  lines.push("Not counted: deleted logs and work on other computers.");
  return lines.join("\n");
}

export async function showUsage({ providerId, accountId, hours, json }, { backend, requestBackend, output, refuse }) {
  const unsupported = backendCapabilityUnsupported(backend, CAPABILITY, "show usage by agent");
  if (unsupported) return refuse(unsupported);
  const { result } = await requestBackend(backend.profile, {
    operation: "account_usage.by_agent", requiredCapabilities: [CAPABILITY],
    body: { schemaVersion: 1, hours, ...(providerId && { providerId }), ...(accountId && { accountId }) },
  }, backend.transportOptions);
  const { complete, fromMs, toMs } = result ?? {};
  const unknownAccountCalls = accountId ? result?.unknownAccountCalls : undefined;
  const rows = Array.isArray(result?.rows) && result.rows.map((row) => usageRow(row, providerId, accountId));
  if (result?.schemaVersion !== 1 || typeof complete !== "boolean" || !count(fromMs) || !count(toMs) ||
      fromMs > toMs || (unknownAccountCalls !== undefined && !count(unknownAccountCalls)) || !rows || rows.includes(null)) {
    return refuse({ code: "backend_transport_malformed_response", message: "The backend returned invalid usage figures." });
  }
  rows.sort((a, b) => a.providerId.localeCompare(b.providerId) ||
    (a.accountId ?? "").localeCompare(b.accountId ?? "") || total(b) - total(a) || b.calls - a.calls);
  output(json ? JSON.stringify({ schemaVersion: 1, kind: "dure.accounts.usage", backend: backend.profile.id,
    fromMs, toMs, complete, rows, unknownAccountCalls })
    : formatUsage(rows, hours, backend.profile.id, complete, unknownAccountCalls));
  return true;
}

export function usageGuidance({ code, remoteCode }, { accountId }, profile) {
  if (CAPABILITY_MISSING.has(code) || code === "backend_capability_unsupported" || remoteCode === "backend_operation_unsupported") {
    return `Backend ${profile.id} predates dure accounts usage. Update the backend to see usage by agent.`;
  }
  if (remoteCode === "provider_account_not_found") return `Backend ${profile.id} has no account named ${accountId}.`;
}
