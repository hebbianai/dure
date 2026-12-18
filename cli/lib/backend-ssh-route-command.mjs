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
const MAX_JUMP_HOST_BYTES = 512;
/** The word a report gives for why a route did not get past a jump host. */
const FAILURE_WORD = /^[a-zA-Z0-9]{1,64}$/;
const MAX_CAPABILITIES_BYTES = 256 * 1024;
const CAPABILITIES_TIMEOUT_MS = 2_500;
const CONTROL = /\p{Cc}/u;

function refused(reason) {
  return new BackendTransportError("backend_transport_ssh_route_unresolved", {
    details: { context: `the route can't be written as a command (${reason})` },
  });
}

/** Whether `word` survives the trip to the shell whole. It may hold no
 * control character. OpenSSH also splits an `-o` value into words before it
 * hands ProxyCommand its raw text, and there a backslash escapes a quote even
 * inside single quotes: a word that ends in a backslash, or has one before a
 * quote, would leave a quote open, and ssh would refuse the option. */
function quotable(word) {
  return !CONTROL.test(word) && !word.endsWith("\\") && !word.includes("\\'");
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
  if (typeof hmux !== "string" || hmux === "" || !quotable(hmux)) throw refused("the Hmux path");
  if (typeof report !== "string" || !isAbsolute(report) || !quotable(report)) {
    throw refused("the report path");
  }
  for (const [word, name] of [[alias, "the alias"], [host, "the address"], [user, "the account"]]) {
    if (typeof word !== "string" || word === "" || word.startsWith("-") || !quotable(word)) {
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

/** `text` without control characters, as it is printed. */
const printable = (text) => text.replaceAll(/\p{Cc}/gu, "");

/** The jump host a report names, as `{name, failure}`: its name in the
 * person's SSH config, and the word for why the route did not get past it. */
function reportedJumpHost({ name: written, failure } = {}) {
  const name = typeof written === "string" ? printable(written) : "";
  return name !== "" &&
    Buffer.byteLength(name) <= MAX_JUMP_HOST_BYTES &&
    typeof failure === "string" &&
    FAILURE_WORD.test(failure)
    ? { name, failure }
    : undefined;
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
    const jumpHost = reportedJumpHost(parsed.jumpHost ?? undefined);
    return new BackendTransportError(routeRefusalCode(parsed.code), {
      details: {
        context: printable(parsed.message),
        routeCode: parsed.code,
        ...(jumpHost && { jumpHost }),
      },
    });
  } catch {
    return undefined;
  } finally {
    closeSync(descriptor);
  }
}

/** What each Hmux file answered about `ssh-route-stdio`; a replaced file is
 * asked again. Only an answer is kept: a question that failed or ran out of
 * time is asked again next time. */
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

/** Whether a `hmux capabilities --json` answer publishes the route command,
 * or undefined for one that can't be read. */
function publishesRouteCommand(answer) {
  if (answer?.kind !== "success") return undefined;
  try {
    const capabilities = JSON.parse(answer.stdout.toString("utf8"))?.capabilities;
    return Array.isArray(capabilities) ? capabilities.includes(ROUTE_STDIO_CAPABILITY) : undefined;
  } catch {
    return undefined;
  }
}

/**
 * Requires the Hmux run as `hmux` to publish `ssh-route-stdio`, asking it once
 * per file with `exchange`, the same bounded runner the profile's ssh runs
 * under, within its own short limit and `deadlineMs`. A question that runs out
 * of time or is stopped fails as any request would.
 */
export async function requireRouteCommand(hmux, { exchange, deadlineMs = Infinity, signal }) {
  const stamp = stampOf(hmux);
  const known = asked.get(hmux);
  let supported = known?.stamp === stamp ? known.supported : undefined;
  if (supported === undefined) {
    const answer = await exchange([hmux, "capabilities", "--json"], Buffer.alloc(0), {
      deadlineMs: Math.max(1, Math.floor(Math.min(CAPABILITIES_TIMEOUT_MS, deadlineMs))),
      maxResponseBytes: MAX_CAPABILITIES_BYTES,
      signal,
    });
    if (answer?.kind === "timeout") throw new BackendTransportError("backend_transport_timeout");
    if (answer?.kind === "aborted") throw new BackendTransportError("backend_transport_aborted");
    supported = publishesRouteCommand(answer);
    if (supported !== undefined) asked.set(hmux, { stamp, supported });
  }
  if (!supported) throw unsupported();
  return hmux;
}
