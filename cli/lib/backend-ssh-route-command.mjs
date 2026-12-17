import { closeSync, constants, fstatSync, openSync, readSync, statSync } from "node:fs";
import { isAbsolute } from "node:path";
import { BackendTransportError } from "./backend-transport-error.mjs";

// The route an SSH backend profile that follows an SSH config alias takes,
// from Hmux, the one owner of where an alias goes: OpenSSH runs
// `hmux ssh-route-stdio` as the profile's ProxyCommand, which resolves the
// alias, checks its jump hosts and starts its ProxyJump or ProxyCommand as the
// app's own connections to the Host do. The profile still dials its saved
// name under `-F /dev/null`, so only its pinned keys vouch for the server at
// the end of the route. The app's backend client writes and reads the same
// (crates/dure-app/backend-client/src/ssh_route.rs, held to
// testdata/ssh-route-proxy-commands.json).

/** The Hmux capability of `hmux ssh-route-stdio`. */
const ROUTE_STDIO_CAPABILITY = "ssh_route_stdio_v1";
/** Where the route command reports a refusal, in a call's material folder. */
export const ROUTE_REPORT_FILE = "route-report.json";
const MAX_ROUTE_CONNECT_TIMEOUT_MS = 45_000;
/** A report is one small JSON object; its message is bounded at 2 KiB. */
const MAX_REPORT_BYTES = 8 * 1024;
const MAX_CAPABILITIES_BYTES = 256 * 1024;
const CAPABILITIES_TIMEOUT_MS = 2_500;
const CONTROL = /\p{Cc}/u;

function refused(reason) {
  return new BackendTransportError("backend_transport_ssh_route_unresolved", {
    details: { context: `the route can't be written as a command (${reason})` },
  });
}

/** `word` in single quotes, each `'` in it closed, escaped and reopened. */
function shellWord(word) {
  return `'${word.replaceAll("'", "'\\''")}'`;
}

/**
 * The ProxyCommand value that runs `hmux ssh-route-stdio` for one connection.
 * OpenSSH hands it to the person's shell after expanding `%` tokens, so every
 * word is single-quoted and every `%` doubled: a path with spaces, quotes,
 * `%`, `$` or non-ASCII characters reaches the command whole. A word with a
 * control character, an alias, address or account that would read as an
 * option, and a relative report path are refused instead.
 */
export function routeProxyCommand({ hmux, alias, host, port, user, connectTimeoutMs, report }) {
  if (typeof hmux !== "string" || hmux === "" || CONTROL.test(hmux)) throw refused("the Hmux path");
  if (typeof report !== "string" || !isAbsolute(report) || CONTROL.test(report)) {
    throw refused("the report path");
  }
  for (const [word, name] of [[alias, "the alias"], [host, "the address"], [user, "the account"]]) {
    if (typeof word !== "string" || word === "" || word.startsWith("-") || CONTROL.test(word)) {
      throw refused(name);
    }
  }
  if (!Number.isInteger(port) || port < 1 || port > 65_535) throw refused("the port");
  const timeout = Math.min(Math.max(1, connectTimeoutMs), MAX_ROUTE_CONNECT_TIMEOUT_MS);
  return [
    shellWord(hmux), "ssh-route-stdio",
    "--alias", shellWord(alias),
    "--host", shellWord(host),
    "--port", String(port),
    "--user", shellWord(user),
    "--connect-timeout-ms", String(timeout),
    "--report", shellWord(report),
  ].join(" ").replaceAll("%", "%%");
}

/** The transport's code for a route refusal Hmux reported as `code`. */
export function routeRefusalCode(code) {
  switch (code) {
    case "hmux_ssh_alias_lost":
    case "hmux_ssh_alias_moved":
    case "hmux_ssh_alias_rerouted":
      return "backend_transport_ssh_route_refused";
    case "hmux_ssh_jump_host_untrusted":
      return "backend_transport_jump_host_untrusted";
    case "hmux_ssh_route_unavailable":
    case "hmux_ssh_host_trust_unavailable":
      return "backend_transport_ssh_route_unresolved";
    default:
      return "backend_transport_ssh_route_failed";
  }
}

/**
 * The route command's refusal at `report`, as the transport's error, or
 * undefined where it wrote none: the route was carried, or never started.
 * Read once, bounded, owner-only and never through a link. Its message, which
 * may name the alias, its addresses and jump hosts, is for the person.
 */
export function readRouteRefusal(report) {
  let descriptor;
  try {
    descriptor = openSync(report, constants.O_RDONLY | constants.O_NOFOLLOW);
  } catch {
    return undefined;
  }
  try {
    const stat = fstatSync(descriptor);
    if (
      !stat.isFile() ||
      (typeof process.getuid === "function" && stat.uid !== process.getuid()) ||
      (stat.mode & 0o077) !== 0 ||
      stat.size > MAX_REPORT_BYTES
    ) {
      return undefined;
    }
    const source = Buffer.alloc(MAX_REPORT_BYTES);
    const length = readSync(descriptor, source, 0, MAX_REPORT_BYTES, 0);
    const parsed = JSON.parse(source.subarray(0, length).toString("utf8"));
    if (
      parsed?.schemaVersion !== 1 ||
      typeof parsed.code !== "string" ||
      typeof parsed.message !== "string"
    ) {
      return undefined;
    }
    return new BackendTransportError(routeRefusalCode(parsed.code), {
      details: { context: parsed.message, routeCode: parsed.code },
    });
  } catch {
    return undefined;
  } finally {
    closeSync(descriptor);
  }
}

/** What each Hmux file answered about `ssh-route-stdio`; a replaced file is
 * asked again. */
const asked = new Map();

function stampOf(hmux) {
  try {
    const stat = statSync(hmux, { bigint: true });
    return `${stat.size}:${stat.mtimeNs}`;
  } catch {
    // A bare name is found on PATH by the shell, and asked once.
    return "";
  }
}

function unsupported() {
  return new BackendTransportError("backend_transport_ssh_route_unsupported");
}

/**
 * Requires the Hmux run as `hmux` to publish `ssh-route-stdio`, asking it once
 * per file with `exchange`, the same bounded runner the profile's ssh runs
 * under, within its own short limit and `deadlineMs`.
 */
export async function requireRouteCommand(hmux, { exchange, deadlineMs = Infinity, signal }) {
  const stamp = stampOf(hmux);
  const known = asked.get(hmux);
  if (known?.stamp === stamp) {
    if (known.supported) return hmux;
    throw unsupported();
  }
  const answer = await exchange([hmux, "capabilities", "--json"], Buffer.alloc(0), {
    deadlineMs: Math.max(1, Math.min(CAPABILITIES_TIMEOUT_MS, deadlineMs)),
    maxResponseBytes: MAX_CAPABILITIES_BYTES,
    signal,
  });
  if (answer?.kind === "aborted") throw new BackendTransportError("backend_transport_aborted");
  let supported = false;
  if (answer?.kind === "success") {
    try {
      const capabilities = JSON.parse(answer.stdout.toString("utf8"))?.capabilities;
      supported = Array.isArray(capabilities) && capabilities.includes(ROUTE_STDIO_CAPABILITY);
    } catch {
      supported = false;
    }
  }
  // An answer that timed out says nothing for good; it is asked again.
  if (answer?.kind !== "timeout") asked.set(hmux, { stamp, supported });
  if (!supported) throw unsupported();
  return hmux;
}
