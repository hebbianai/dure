// What the CLI says about the Dure app's SSH host list, and the `dure client
// host` commands. The desktop app owns that list: `dure client host add` adds
// to it, and every `--host` that takes an app SSH host ID reads from it
// through the running app. `dure client host ports` lists a host's ports and
// forwards them through the app as its Ports do.

import { AppControlClientError, appCapabilityFeature } from "./app-control-client.mjs";
import {
  boundedIdentity, boundedPath, humanReceiptIdentity, invalidRequest, readCommandTail,
} from "./client-command-tail.mjs";
import { formatKeyWait, keyWaitExitCode, keyWaitTimeoutMs } from "./app-ssh-host-key-wait.mjs";
import { commandGroupHelp, unknownCommand } from "./command-help.mjs";

const ADD_COMMAND =
  "dure client host add <SSH_CONFIG_ALIAS> (or --hostname HOST --user USER)";

/** Where the host ID that `--host <APP_SSH_HOST_ID>` takes comes from. */
export const APP_SSH_HOST_ID_SOURCE =
  `<APP_SSH_HOST_ID> is the host.id that ${ADD_COMMAND} prints, ` +
  "or a host in the Dure app's SSH hosts screen.";

/** What comes after a backend runs on the server: signing a provider in on
 * its host, from this computer. */
export function providerSignInNext(backendId = "ID") {
  return `To run agents there, sign a provider in on its host: dure accounts add PROVIDER --backend ${backendId} ` +
    "(see dure accounts help).";
}

/** The `dure client host` commands, each one request to the app. */
export const CLIENT_HOST_COMMANDS = Object.freeze({
  command: "dure client host",
  title: "dure client host — add a server to the Dure app's SSH hosts, check its key and reach its ports",
  rows: [
    {
      name: "add",
      usage: [
        "dure client host add <SSH_CONFIG_ALIAS> [--name NAME] [--fingerprint SHA256:...] [--json]",
        "dure client host add --hostname HOST --user USER [--port PORT]",
        "                     [--identity-file PATH] [--name NAME] [--fingerprint SHA256:...] [--json]",
      ],
      summary: [
        "Add an SSH host to the app; prints the host.id that --host takes",
        "and whether the server's host key is trusted",
      ],
    },
    {
      name: "key",
      usage: ["dure client host key <APP_SSH_HOST_ID> [--fingerprint SHA256:...] [--json]"],
      summary: ["Check that host's key again; --fingerprint as for host add"],
    },
    {
      name: "key",
      usage: ["dure client host key <APP_SSH_HOST_ID> --wait [--timeout SECONDS] [--json]"],
      summary: ["Wait for the person's answer on the app's card about its key"],
    },
    {
      name: "ports",
      usage: ["dure client host ports <APP_SSH_HOST_ID> [--forward PORT | --stop PORT] [--json]"],
      summary: ["List the ports your processes listen on there; forward one here"],
    },
  ],
  notes: [
    { text: "Host add, key and ports use the app's durable SSH registration, so they need the app running on this computer." },
    { about: ["key", "ports"], text: APP_SSH_HOST_ID_SOURCE },
    {
      about: ["add"],
      text: `The returned host.id works with --host here and with dure profiles add and dure backend install.
An alias imports ~/.ssh/config. Explicit destinations use a key file or normal SSH authentication.`,
    },
    {
      about: ["add", "key"],
      text: `registration.trust says whether the server's host key is trusted: known, unknown, changed or
unchecked, with the fingerprint it showed to a handshake that logs in to nothing. Its advice is
for the person, with their one-time command for an unknown key. An unknown key also waits on a
card in the app, where the person accepts or declines it; trust.ask says whether it is waiting or
declined. The card names the Agent in the Session this CLI runs in as the one that asked.`,
    },
    {
      about: ["key"],
      text: `Host key checks a registered host the same way and prints trust.
Host key --wait waits for the person's answer on that card, up to --timeout SECONDS (default 600;
0 reads it once). It reads the card from the app and never connects to the server. It exits 0
when Dure holds a key it accepted for the host, 1 when the person declined it or the card closed
without one, and 124 when the card still waits.`,
    },
    {
      about: ["add", "key"],
      text: `--fingerprint SHA256:... trusts the server's key if it is exactly that one, nothing is on file
for it, and Dure has never checked, connected to or shown that host on this computer. Pass one
the person or the server's provider gave, on the first host add: afterwards, and for a
fingerprint Dure printed, a person accepts the key. trust.given says what became of it; any
outcome but accepted or alreadyTrusted exits 1. The key is kept in Dure's own known_hosts,
never in ~/.ssh.`,
    },
    {
      about: ["add"],
      text: "Registration creates no session. The first terminal open installs Hmux if it is missing.",
    },
    {
      about: ["ports"],
      text: `Host ports lists the TCP ports the host user's own processes listen on, and this computer's
forwards to them. --forward PORT forwards one to a loopback port here, the same number when it
is free, and the app opens it again at every launch until --stop PORT.`,
    },
  ],
});

const KEY_CHECK_STATES = new Set(["known", "unknown", "changed", "unchecked"]);
const GIVEN_OUTCOMES = new Set([
  "accepted", "alreadyTrusted", "mismatch", "shownBefore", "replaced", "notUnknown", "refused",
]);
const UPDATE_FOR_KEY_CHECK = "This Dure app does not check a host's key when it adds it; update it.";
const ASK_THE_PERSON =
  "  Ask the person to do this. A fingerprint Dure printed is never taken from --fingerprint.";
/** What a card in the app asking about the key means, by its state. */
const KEY_ASK_LINES = Object.freeze({
  waiting: "  A card in the Dure app asks the person to accept or decline this key. " +
    "dure client host key with this host's ID and --wait waits for the answer.",
  declined: "  The person declined this key in the Dure app. Only they can ask again, from the host's row.",
});
const FINGERPRINT = /^SHA256:[A-Za-z0-9+/]{43}$/;

/** The key check a receipt carries, or `unchecked` from an app that sent none
 * this CLI reads. For a `fingerprint` given, what became of it, which says
 * nothing was trusted where the app did not say. */
function hostKeyCheck(trust, fingerprint) {
  const said = trust?.state === "known" ? trust.fingerprint : trust?.advice;
  const check = KEY_CHECK_STATES.has(trust?.state) && typeof said === "string"
    ? trust
    : { state: "unchecked", advice: UPDATE_FOR_KEY_CHECK, detail: null };
  if (fingerprint === undefined) return check;
  const given = trust?.given;
  return {
    ...check,
    given: given?.fingerprint === fingerprint && GIVEN_OUTCOMES.has(given.outcome) && typeof given.advice === "string"
      ? given
      : { fingerprint, outcome: "refused", advice: "The Dure app did not say what became of the fingerprint, so nothing was trusted." },
  };
}

/** The `dure client host` actions. */
export const HOST_ACTIONS = new Set(CLIENT_HOST_COMMANDS.rows.map((row) => row.name));

function tcpPort(value, flag) {
  if (value === undefined) return undefined;
  if (!/^\d+$/.test(value) || Number(value) < 1 || Number(value) > 65535) {
    throw invalidRequest(`${flag} takes a port from 1 to 65535.`);
  }
  return Number(value);
}

/** `dure client host ports`: list, or forward or stop one port first. */
function parseHostPortsCommand(tail) {
  const { options, target } = readCommandTail(tail, {
    values: new Map([["--forward", "forward"], ["--stop", "stop"]]),
    flags: new Map([["--json", "json"]]),
    optionLabel: "client host ports",
  });
  if (options.forward !== undefined && options.stop !== undefined) {
    throw invalidRequest("Choose --forward or --stop, not both.");
  }
  const forward = tcpPort(options.forward, "--forward");
  const stop = tcpPort(options.stop, "--stop");
  const body = { hostId: boundedIdentity(target, "SSH host ID"),
    ...(forward !== undefined && { forward }), ...(stop !== undefined && { stop }) };
  return { domain: "host", action: "ports", path: "/ssh/hosts/ports", body, advice: APP_SSH_HOST_ADVICE };
}

/** `dure client host` and the words after it, as the help they ask for or
 * a request to the app for `add`, `key` or `ports`. */
export function parseHostCommand(args) {
  const help = commandGroupHelp(CLIENT_HOST_COMMANDS, args);
  if (help !== undefined) return { help: true, text: help };
  const [action, ...tail] = args;
  if (!HOST_ACTIONS.has(action)) throw invalidRequest(unknownCommand(CLIENT_HOST_COMMANDS, action));
  return { help: false, ...parseHostAction(action, tail) };
}

function parseHostAction(action, tail) {
  if (action === "ports") return parseHostPortsCommand(tail);
  const fingerprint = (value) => {
    if (value === undefined) return {};
    if (!FINGERPRINT.test(value)) {
      throw invalidRequest("--fingerprint takes the key's SHA256 fingerprint as ssh-keygen -l prints it: SHA256: and 43 characters.");
    }
    return { fingerprint: value };
  };
  const values = new Map([["--fingerprint", "fingerprint"]]);
  const flags = new Map([["--json", "json"]]);
  if (action === "key") {
    values.set("--timeout", "timeout");
    flags.set("--wait", "wait");
    const { options, target } = readCommandTail(tail, { values, flags, optionLabel: "client host key" });
    const hostId = boundedIdentity(target, "SSH host ID");
    if (options.wait) {
      if (options.fingerprint !== undefined) throw invalidRequest("--wait reads the card; it takes no --fingerprint.");
      const wait = { timeoutMs: keyWaitTimeoutMs(options.timeout) };
      return { domain: "host", action, wait, path: "/ssh/hosts/key/ask", body: { hostId }, advice: APP_SSH_HOST_ADVICE };
    }
    if (options.timeout !== undefined) throw invalidRequest("--timeout goes with --wait.");
    const body = { hostId, ...fingerprint(options.fingerprint) };
    return { domain: "host", action, path: "/ssh/hosts/key", body, advice: APP_SSH_HOST_ADVICE };
  }
  if (action !== "add") throw invalidRequest(unknownCommand(CLIENT_HOST_COMMANDS, action));
  for (const [flag, key] of [["--hostname", "host"], ["--user", "user"], ["--port", "port"],
    ["--identity-file", "keyPath"], ["--name", "name"]]) values.set(flag, key);
  const { options, target } = readCommandTail(tail, { values, flags, optionLabel: "client host add" });
  const body = {};
  if (target !== undefined) {
    if (["host", "user", "port", "keyPath"].some((key) => options[key] !== undefined)) {
      throw invalidRequest("Choose an SSH config alias or explicit connection options, not both.");
    }
    body.sshConfigAlias = boundedIdentity(target, "SSH config alias");
  } else {
    body.host = boundedIdentity(options.host, "hostname");
    body.user = boundedIdentity(options.user, "user");
    if (options.port !== undefined) {
      if (!/^\d+$/.test(options.port) || Number(options.port) < 1 || Number(options.port) > 65535) {
        throw invalidRequest("port must be an integer from 1 to 65535.");
      }
      body.port = Number(options.port);
    }
    if (options.keyPath !== undefined) body.keyPath = boundedPath(options.keyPath);
  }
  if (options.name !== undefined) body.name = boundedIdentity(options.name, "name");
  return { domain: "host", action, path: "/ssh/hosts/add", body: { ...body, ...fingerprint(options.fingerprint) }, advice: APP_SSH_HOST_ADVICE };
}

/** Names the Session the CLI runs in, `sessionId`, as the one that asked, on
 * a host add or key check the app can take it with: the card then names the
 * Agent in it. It is the CLI's word, never an identity the app checks. */
export function addHostAsker(command, descriptor, sessionId) {
  if (command.action === "ports" || command.wait || !sessionId
    || !appCapabilityFeature(descriptor, "ssh_hosts.add_v1", "asked_by_v1")) return;
  command.body.askerSessionId = sessionId;
}

/** Refuses a host command the running app can't do, before asking it: an
 * app that would ignore a fingerprint must never seem to have checked it. */
export function requireHostCapability(command, descriptor) {
  if (!descriptor) return;
  const required = command.wait ? "key_wait_v1" : command.action === "key" ? "key_v1"
    : command.action === "ports" ? "ports_v1"
      : command.body.fingerprint !== undefined ? "given_fingerprint_v1" : null;
  if (!descriptor.capabilities?.includes("ssh_hosts.add_v1")) {
    throw new AppControlClientError("client_capability_missing", "Update the running Dure app; ssh_hosts.add_v1 is required.");
  }
  if (required && !appCapabilityFeature(descriptor, "ssh_hosts.add_v1", required)) {
    const what = { key_v1: "check a registered host's key", key_wait_v1: "wait for the answer about a host's key",
      ports_v1: "list or forward a host's ports" }[required]
      ?? "take a host key fingerprint";
    throw new AppControlClientError("client_capability_missing", `Update the running Dure app; it can't ${what}.`);
  }
}

/** The report of a host command, from the app's answer `member`. */
export function hostReport(command, member) {
  const fingerprint = command.body.fingerprint;
  if (command.action === "ports") return hostPortsReport(command, member);
  if (command.action === "key") {
    if (member.ok !== true || member.host?.id !== command.body.hostId) {
      throw new AppControlClientError("client_response_invalid", "The Dure app answered about another SSH host.");
    }
    return { kind: "dure.client_host.key", action: "key", host: member.host, trust: hostKeyCheck(member.trust, fingerprint) };
  }
  if (!humanReceiptIdentity(member.host?.id) || member.persisted !== true || typeof member.created !== "boolean") {
    throw new AppControlClientError("client_response_invalid", "Dure SSH host registration receipt is invalid; inspect the app before registering again.");
  }
  return { kind: "dure.client_host.add", action: "add", registration: { ...member, trust: hostKeyCheck(member.trust, fingerprint) } };
}

const isPort = (value) => Number.isSafeInteger(value) && value >= 1 && value <= 65535;
const isText = (value) => typeof value === "string";
const LOCAL_URL = /^http:\/\/localhost:(\d{1,5})\/$/;

/** A forward as the app reported it, rebuilt from the fields this CLI knows,
 * or undefined: `url` must open the forward's own loopback port here. */
function portForward(forward, remotePort) {
  const failure = forward?.failure;
  if (forward?.remotePort !== remotePort || !isPort(forward.localPort)
    || LOCAL_URL.exec(forward.url ?? "")?.[1] !== String(forward.localPort)
    || (failure !== undefined && !(isText(failure?.code) && isText(failure?.message)))) return undefined;
  return { remotePort, localPort: forward.localPort, url: forward.url,
    ...(failure && { failure: { code: failure.code, message: failure.message } }) };
}

/** One port as the app reported it, rebuilt, or undefined. `listening` is
 * absent when the ports could not be read. */
function portRow(row, listed) {
  if (!isPort(row?.port) || (listed ? typeof row.listening !== "boolean" : row.listening !== undefined)
    || (row.process !== undefined && !isText(row.process))) return undefined;
  const forward = row.forward === undefined ? undefined : portForward(row.forward, row.port);
  if (row.forward !== undefined && !forward) return undefined;
  return { port: row.port, ...(listed && { listening: row.listening }),
    ...(row.process !== undefined && { process: row.process }), ...(forward && { forward }) };
}

function hostPortsReport(command, member) {
  const { forward, stop, hostId } = command.body;
  const listed = member.listError === undefined;
  const ports = Array.isArray(member.ports) ? member.ports.map((row) => portRow(row, listed)) : [undefined];
  const forwarded = forward === undefined ? undefined : portForward(member.forwarded, forward);
  const stopped = stop === undefined ? undefined : member.stopped;
  if (member.ok !== true || member.host?.id !== hostId || !isText(member.host.name)
    || ports.includes(undefined) || new Set(ports.map((row) => row.port)).size !== ports.length
    || (!listed && !(isText(member.listError) && member.listError.trim()))
    || (forward !== undefined && !forwarded)
    || (stop !== undefined && (stopped?.remotePort !== stop || typeof stopped.forwarded !== "boolean"))) {
    throw new AppControlClientError("client_response_invalid", "The Dure app's answer about the host's ports is invalid.");
  }
  return { kind: "dure.client_host.ports", action: "ports", host: { id: hostId, name: member.host.name }, ports,
    ...(!listed && { listError: member.listError }),
    ...(forwarded && { forwarded }),
    ...(stopped && { stopped: { remotePort: stop, forwarded: stopped.forwarded } }) };
}

/** 1 where a fingerprint was given and not taken. The host is added all the
 * same: the receipt says what is missing. 1 too where the ports could not be
 * read and nothing else was asked. */
export function hostExitCode(report) {
  if (report.kind === "dure.client_host.key_wait") return keyWaitExitCode(report);
  if (report.kind === "dure.client_host.ports") {
    return report.listError !== undefined && !report.forwarded && !report.stopped ? 1 : 0;
  }
  const given = (report.registration ?? report).trust?.given?.outcome;
  return given === undefined || given === "accepted" || given === "alreadyTrusted" ? 0 : 1;
}

/** A host command's report as text. */
export function formatHostReport(report) {
  if (report.kind === "dure.client_host.key_wait") return formatKeyWait(report);
  if (report.kind === "dure.client_host.ports") return formatHostPorts(report);
  return report.kind === "dure.client_host.add"
    ? formatHostRegistration(report.registration)
    : formatHostKey(report);
}

/** Each port on one line: what holds it there and where it opens here. */
function formatHostPorts({ host, ports, listError, forwarded, stopped }) {
  const lines = [`Ports on SSH host ${printable(host.id)}:`];
  if (listError !== undefined) lines.push(`  Dure couldn't read the ports: ${printable(listError)}`);
  else if (ports.length === 0) lines.push("  Nothing of yours listens on a port there.");
  const width = Math.max(0, ...ports.map((row) => printable(row.process ?? "").length));
  for (const row of ports) {
    const what = row.listening === false ? "not listening now" : printable(row.process ?? "");
    const here = row.forward
      ? `${row.forward.localPort === row.port ? "" : "→ "}${printable(row.forward.url)}`
      : "";
    lines.push(`  ${String(row.port).padStart(5)}  ${what.padEnd(Math.max(width, 17))}  ${here}`.trimEnd());
    if (row.forward?.failure) {
      lines.push(`         The last connection failed: ${printable(row.forward.failure.message)}`);
    }
  }
  if (forwarded) {
    lines.push(`✓ Forwarded port ${forwarded.remotePort} to ${printable(forwarded.url)}; it opens again at every launch until --stop ${forwarded.remotePort}.`);
  }
  if (stopped) {
    lines.push(stopped.forwarded
      ? `✓ Stopped forwarding port ${stopped.remotePort}.`
      : `Port ${stopped.remotePort} was not forwarded; nothing to stop.`);
  }
  return lines.join("\n");
}

/** Text from the app, on one terminal line, without the invisible marks that
 * would reorder or hide it: some comes from a remote host. */
const printable = (text) => String(text)
  .replace(/[\u0000-\u001f\u007f-\u009f\u2028\u2029]/g, " ")
  .replace(/\p{Cf}/gu, "");

/** The `host add` receipt as text: the Host's ID and what its key check found.
 * What a route printed is quoted apart from Dure's own words. */
function formatHostRegistration({ host, created, trust }) {
  const added = `✓ SSH host ${created ? "registered" : "already registered"} → ${printable(host.id)}`;
  return [added, ...trustLines(trust)].join("\n");
}

function formatHostKey({ host, trust }) {
  return [`SSH host ${printable(host.id)}:`, ...trustLines(trust)].join("\n");
}

function trustLines(trust) {
  const key = trust.fingerprint ? ` (${printable(trust.keyType)} ${printable(trust.fingerprint)})` : "";
  const taken = trust.given && (trust.given.outcome === "accepted" || trust.given.outcome === "alreadyTrusted");
  return [
    trust.state === "known"
      ? `  Its host key is trusted${key}.`
      : `  Host key ${trust.state}${key}: ${printable(trust.advice)}`,
    ...(typeof trust.detail === "string" ? [`  The route said: ${JSON.stringify(printable(trust.detail))}`] : []),
    ...(trust.given ? [`${taken ? "✓" : "✗"} --fingerprint ${printable(trust.given.outcome)}: ${printable(trust.given.advice)}`] : []),
    ...(trust.state === "unknown" && Object.hasOwn(KEY_ASK_LINES, trust.ask?.state)
      ? [KEY_ASK_LINES[trust.ask.state]]
      : trust.state === "unknown" || trust.state === "changed" ? [ASK_THE_PERSON] : []),
  ];
}

const OPEN_THE_APP =
  "Dure keeps SSH hosts in its desktop app: open the Dure app on this computer, " +
  "or ask the person to, then run this again. " +
  "dure diagnostics --json shows which app this CLI looks for.";

/** What to do when the app cannot answer a request about its SSH hosts, by
 * refusal code, for `requestAppControl`'s `advice`. */
export const APP_SSH_HOST_ADVICE = Object.freeze({
  client_unavailable: OPEN_THE_APP,
  client_request_failed: OPEN_THE_APP,
  // The descriptor's port now belongs to another app: this one has quit.
  unauthorized: OPEN_THE_APP,
  // The app runs without the window that keeps the list.
  frontend_unavailable: OPEN_THE_APP,
  ssh_host_not_found: `Add the server with ${ADD_COMMAND} and pass the host.id it prints.`,
});
