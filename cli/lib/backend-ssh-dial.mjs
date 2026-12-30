import { existsSync, readdirSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { refusedKeyFile } from "./app-control-location.mjs";
import { profileHostLink } from "./backend-profiles.mjs";
import { profileSshProgram } from "./backend-ssh-options.mjs";
import {
  readRouteRefusal,
  requireRouteCommand,
  routeProxyCommand,
} from "./backend-ssh-route-command.mjs";
import { BackendTransportError } from "./backend-transport-error.mjs";
import { hmuxCommand as defaultHmuxCommand } from "./hmux-command.mjs";
import { isSshHostWord } from "./ssh-config-address.mjs";

// One ssh run over an SSH backend profile: its route, the run itself, and
// how a failed one is described. Every command that reaches a profile's host
// runs through `exchangeOverSshProfile`.

/** The address and account an SSH profile was saved with. */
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

const WINDOWS = process.platform === "win32";

function agentRuns() {
  if (WINDOWS) {
    try {
      return readdirSync("\\\\.\\pipe\\").includes("openssh-ssh-agent");
    } catch {
      return false;
    }
  }
  const socket = process.env.SSH_AUTH_SOCK;
  if (!socket) return false;
  try {
    return statSync(socket).isSocket();
  } catch {
    return false;
  }
}

/** The keys ssh tries for a Host without a key file, as the backend client's
 * `default_ssh_key_paths` lists them. */
const DEFAULT_KEYS = ["id_rsa", "id_ecdsa", "id_ecdsa_sk", "id_ed25519", "id_ed25519_sk", "id_xmss", "id_dsa"];

/** Why Windows' ssh passed over a key this profile offers, if it did. It goes
 * on without such a key, so the server's refusal says nothing of it. */
function passedOver(profile, identityPath) {
  if (!WINDOWS) return undefined;
  const keys = profile.auth.kind === "identity_file"
    ? [identityPath]
    : DEFAULT_KEYS.map((name) => join(homedir(), ".ssh", name)).filter((path) => existsSync(path));
  for (const key of keys) {
    const refused = refusedKeyFile(key);
    if (refused) return refused;
  }
  return undefined;
}

function loginFailure(profile, references, { identityPath }) {
  const refused = passedOver(profile, identityPath);
  if (refused?.command) return `${refused.why} Close it in PowerShell, then try again: ${refused.command}`;
  let advice;
  if (refused) {
    advice = refused.why;
  } else if (profile.auth.kind === "identity_file") {
    advice = "The server rejected the selected key. Check Key file for this Host and the server's authorized keys.";
  } else if (agentRuns()) {
    advice = "The server accepted no key. Dure tried the ssh-agent and the default keys in ~/.ssh. " +
      "Choose Key file for this Host, or use ssh-add to load a key with a passphrase.";
  } else {
    advice = "No ssh-agent is running here, and the server accepted none of the default keys in ~/.ssh. " +
      (WINDOWS
        ? "Choose Key file for this Host, or start Windows' OpenSSH Authentication Agent service and load a key using ssh-add."
        : "Choose Key file for this Host, or start an ssh-agent and load a key with a passphrase using ssh-add.");
  }
  if (!references.hostLink) return advice;
  const hostId = profileHostLink(profile, references.hostLink)?.hostId ?? "<SSH host ID>";
  return advice + ` After changing the Host, refresh this profile with \`dure profiles add ${profile.id} --host ${hostId}\`.`;
}

/** How a failed ssh run ended and, when the result says, where it went.
 * ssh's own output stays withheld (`exchangeSshStdio`). */
export function describeSshFailure(exchange) {
  const ending = exchange?.loginFailure ?? (
    exchange?.kind === "nonzero"
      ? exchange.signal
        ? `ssh was ended by ${exchange.signal}`
        : `ssh exited with status ${exchange.code}`
      : (SSH_ENDINGS[exchange?.kind] ?? SSH_ENDINGS.unavailable)
  );
  return exchange?.destination
    ? `${describeSshDestination(exchange.destination)}: ${ending}`
    : ending;
}

/**
 * Runs `ssh` once over an SSH profile: pins its material for the call and
 * runs the argv `build(material, { proxyCommand, sshCommand })` makes with
 * `sshExchange`. A profile that follows an SSH config alias takes the alias's
 * route from Hmux (`hmuxCommand`) as its ProxyCommand, and a refusal of that
 * route is thrown as its own error. The result carries `destination`, the
 * saved address and the alias, so a failure can say where it went.
 */
export async function exchangeOverSshProfile(
  profile,
  references,
  build,
  input,
  {
    sshCommand = profileSshProgram(),
    sshExchange,
    hmuxCommand = defaultHmuxCommand(),
    now = () => performance.now(),
    ...exchangeOptions
  },
) {
  if (sshCommand === null) throw new BackendTransportError("backend_transport_ssh_missing");
  const alias = references?.route?.sshConfigAlias;
  // Hmux's route command runs only on Unix.
  if (alias !== undefined && WINDOWS) {
    throw new BackendTransportError("backend_transport_ssh_route_windows");
  }
  const destination = {
    ...savedSshDestination(profile),
    ...(alias === undefined ? {} : { alias }),
  };
  const started = now();
  const hmux =
    alias === undefined
      ? undefined
      : await requireRouteCommand(hmuxCommand, {
          exchange: sshExchange,
          deadlineMs: exchangeOptions.deadlineMs,
          signal: exchangeOptions.signal,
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
    const proxyCommand =
      hmux === undefined
        ? undefined
        : routeProxyCommand({
            hmux,
            alias,
            host: profile.transport.host,
            port: profile.transport.port,
            user: profile.transport.user,
            connectTimeoutMs: profile.transport.connectTimeoutMs,
            report: material.routeReport,
          });
    const exchange = await sshExchange(
      build(material, { proxyCommand, sshCommand }),
      input,
      exchangeOptions,
    );
    if (proxyCommand !== undefined && exchange?.kind !== "success") {
      const refusal = readRouteRefusal(material.routeReport);
      if (refusal !== undefined) throw refusal;
    }
    return {
      ...(exchange ?? { kind: "unavailable" }),
      destination,
      ...(exchange?.loginDenied && { loginFailure: loginFailure(profile, references, material) }),
    };
  } finally {
    material.dispose();
  }
}
