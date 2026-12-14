import { profileKnownHostsName } from "./backend-ssh-options.mjs";
import { BackendTransportError } from "./backend-transport-error.mjs";
import {
  MAX_SSH_CONFIG_ANSWER_BYTES,
  isSshHostWord,
  sshConfigAddressOf,
  sshConfigLookupArgv,
} from "./ssh-config-address.mjs";

// One ssh run over an SSH backend profile: where it goes, the run itself,
// and how a failed one is described. Every command that reaches a profile's
// host runs through `exchangeOverSshProfile`.

/** Where an SSH profile's connections go when it follows no alias: the
 * address it was saved with. */
export function savedSshDestination({ transport: { host, port, user } }) {
  return { host, port, user };
}

export function isSshDestination(destination) {
  return (
    isSshHostWord(destination?.host) &&
    Number.isInteger(destination.port) &&
    destination.port >= 1 &&
    destination.port <= 65_535
  );
}

/**
 * Where one connection of an SSH profile goes. A profile that follows an SSH
 * config alias (`references.route`) dials the HostName and Port that
 * `ssh -G` gives that alias now, run by `sshExchange` like every other ssh,
 * within the profile's connect timeout and the request's own deadline. It
 * still logs in as its saved user, under `-F /dev/null` and with only its
 * own pinned keys, which `HostKeyAlias` looks up under the saved name:
 * another machine at that address is refused as before.
 */
export async function resolveSshDestination(
  profile,
  references,
  { deadlineMs = Infinity, signal, sshCommand = "ssh", sshExchange },
) {
  const saved = savedSshDestination(profile);
  const alias = references?.route?.sshConfigAlias;
  if (alias === undefined) return saved;
  const answer = isSshHostWord(alias)
    ? await sshExchange(sshConfigLookupArgv(sshCommand, alias), Buffer.alloc(0), {
        deadlineMs: Math.min(profile.transport.connectTimeoutMs, deadlineMs),
        maxResponseBytes: MAX_SSH_CONFIG_ANSWER_BYTES,
        signal,
      })
    : undefined;
  // As any request whose time ran out, or that was stopped.
  if (answer?.kind === "timeout") throw new BackendTransportError("backend_transport_timeout");
  if (answer?.kind === "aborted") throw new BackendTransportError("backend_transport_aborted");
  const address =
    answer?.kind === "success" ? sshConfigAddressOf(answer.stdout.toString("utf8")) : null;
  if (address === null) {
    throw new BackendTransportError("backend_transport_ssh_route_unresolved", {
      details: { context: `\`ssh -G ${alias}\` named no host and port` },
    });
  }
  return {
    ...address,
    user: saved.user,
    alias,
    hostKeyAlias: profileKnownHostsName(saved.host, saved.port),
  };
}

/** `user@host:port`, and the alias it was found through. */
export function describeSshDestination({ user, host, port, alias }) {
  const address = host.includes(":") ? `[${host}]` : host;
  return `${user}@${address}:${port}${alias === undefined ? "" : ` (via alias ${alias})`}`;
}

const SSH_ENDINGS = Object.freeze({
  aborted: "ssh was stopped",
  output_limit: "ssh wrote more than its limit",
  timeout: "ssh did not finish before its deadline",
  unavailable: "ssh could not run",
});

/** How a failed ssh run ended and, when the result says, where it went.
 * ssh's own output stays withheld (`exchangeSshStdio`). */
export function describeSshFailure(exchange) {
  const ending =
    exchange?.kind === "nonzero"
      ? exchange.signal
        ? `ssh was ended by ${exchange.signal}`
        : `ssh exited with status ${exchange.code}`
      : (SSH_ENDINGS[exchange?.kind] ?? SSH_ENDINGS.unavailable);
  return exchange?.destination
    ? `${describeSshDestination(exchange.destination)}: ${ending}`
    : ending;
}

/**
 * Runs `ssh` once over an SSH profile: finds where the profile's connection
 * goes now, pins its material for the call, and runs the argv
 * `build(material, { destination, sshCommand })` makes with `sshExchange`.
 * The lookup and the run share the one `deadlineMs`. The result carries
 * `destination`, so a failure can say where it went.
 */
export async function exchangeOverSshProfile(
  profile,
  references,
  build,
  input,
  { sshCommand = "ssh", sshExchange, now = () => performance.now(), ...exchangeOptions },
) {
  const started = now();
  const destination = await resolveSshDestination(profile, references, {
    deadlineMs: exchangeOptions.deadlineMs,
    signal: exchangeOptions.signal,
    sshCommand,
    sshExchange,
  });
  if (exchangeOptions.deadlineMs !== undefined) {
    const left = Math.floor(exchangeOptions.deadlineMs - (now() - started));
    if (left < 1) throw new BackendTransportError("backend_transport_timeout");
    exchangeOptions.deadlineMs = left;
  }
  let material;
  try {
    material = references.pin();
  } catch (cause) {
    throw new BackendTransportError("backend_transport_reference_unavailable", { cause });
  }
  try {
    const exchange = await sshExchange(
      build(material, { destination, sshCommand }),
      input,
      exchangeOptions,
    );
    return { ...(exchange ?? { kind: "unavailable" }), destination };
  } finally {
    material.dispose();
  }
}
