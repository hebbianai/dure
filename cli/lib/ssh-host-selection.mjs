// One owner for reading and selecting the desktop app's SSH hosts from its
// published registry (`agents.json`). Exact host IDs always win; display names
// and SSH config aliases select a host only when they identify one host
// unambiguously.

import { isDureSshHostIdV1 } from "./contracts/protocol-identity.mjs";

const MAX_SELECTOR_LENGTH = 2048;

export class SshHostSelectionError extends Error {
  constructor(code, message, { candidates } = {}) {
    super(message);
    this.name = "SshHostSelectionError";
    this.code = code;
    if (candidates) this.candidates = candidates;
  }
}

/** A display name as people type it: trimmed, collapsed spaces, case-folded,
 * matching `agentNameKey` in `client-registry.mjs`. */
const sshHostNameKey = (name) =>
  String(name ?? "").trim().replace(/\s+/g, " ").toLowerCase();

/** Printable one-line text without control or bidirectional format marks. */
export const printableHostText = (text) =>
  String(text ?? "")
    .replace(/[\u0000-\u001f\u007f-\u009f\u2028\u2029]/g, " ")
    .replace(/\p{Cf}/gu, "");

/** Normalizes `sshHosts` from `agents.json`, dropping malformed rows without
 * discarding the rest of the list. */
export function normalizeRegistrySshHosts(raw) {
  if (!Array.isArray(raw)) return [];
  const hosts = [];
  for (const item of raw) {
    if (!item || typeof item !== "object" || Array.isArray(item)) continue;
    if (typeof item.id !== "string" || !isDureSshHostIdV1(item.id)) continue;
    const name = typeof item.name === "string" ? item.name.trim() : "";
    const sshConfigAlias =
      typeof item.sshConfigAlias === "string" && item.sshConfigAlias.trim()
        ? item.sshConfigAlias.trim()
        : null;
    const host = typeof item.host === "string" ? item.host.trim() : "";
    const port =
      Number.isSafeInteger(item.port) && item.port >= 1 && item.port <= 65535
        ? item.port
        : null;
    const user = typeof item.user === "string" ? item.user.trim() : "";
    hosts.push({
      id: item.id,
      name,
      sshConfigAlias,
      ...(host ? { host } : {}),
      ...(port !== null ? { port } : {}),
      ...(user ? { user } : {}),
    });
  }
  return hosts;
}

/** Formats a host's app display name beside its ID when the name differs. */
export function formatAppSshHostLabel(host) {
  const id = printableHostText(host?.id ?? "").trim();
  const name = printableHostText(host?.name ?? "").trim();
  return name && name !== id ? `${name} (${id})` : id;
}

function dedupeHosts(hosts) {
  const seen = new Set();
  return hosts.filter((host) => {
    if (seen.has(host.id)) return false;
    seen.add(host.id);
    return true;
  });
}

/** Selects one registered app SSH host from `sshHosts` by exact ID, display
 * name, or SSH config alias. Refuses ambiguity rather than guessing. */
export function selectAppSshHost(sshHosts, rawSelector) {
  const selector = typeof rawSelector === "string" ? rawSelector.trim() : "";
  if (
    !selector ||
    selector.length > MAX_SELECTOR_LENGTH ||
    /[\u0000-\u001f\u007f]/.test(selector)
  ) {
    return { error: "selector_invalid" };
  }
  if (!Array.isArray(sshHosts) || sshHosts.length === 0) {
    return { error: "not_found" };
  }
  const exact = sshHosts.find((host) => host.id === selector);
  if (exact) return { host: exact };

  const key = sshHostNameKey(selector);
  const named = sshHosts.filter((host) => host.name && sshHostNameKey(host.name) === key);
  const aliased = sshHosts.filter((host) => host.sshConfigAlias === selector);

  if (named.length === 1) {
    const combined = dedupeHosts([...named, ...aliased]);
    if (combined.length > 1) return { error: "ambiguous", candidates: combined };
    return { host: named[0] };
  }
  if (named.length > 1) {
    return { error: "ambiguous", candidates: dedupeHosts([...named, ...aliased]) };
  }
  if (aliased.length === 1) return { host: aliased[0] };
  if (aliased.length > 1) return { error: "ambiguous", candidates: aliased };
  return { error: "not_found" };
}

/** Resolves a CLI `--host` or `<HOST>` selector to the app SSH host's canonical
 * ID using the app's published `sshHosts` list. Unknown selectors pass through
 * so a host ID added just before `agents.json` flushed still reaches the app. */
export function resolveAppSshHostId(
  rawSelector,
  { registry, allowLocal = false } = {},
) {
  if (allowLocal && rawSelector === "local") return "local";
  const hosts = Array.isArray(registry?.sshHosts) ? registry.sshHosts : [];
  if (hosts.length === 0) return rawSelector;
  const selected = selectAppSshHost(hosts, rawSelector);
  if (selected.host) return selected.host.id;
  if (selected.error === "ambiguous") {
    const names = selected.candidates.map(formatAppSshHostLabel).join(", ");
    throw new SshHostSelectionError(
      "invalid_request",
      `More than one SSH host matches ${JSON.stringify(printableHostText(rawSelector))}: ${names}. Specify the exact host ID.`,
      { candidates: selected.candidates },
    );
  }
  return rawSelector;
}
