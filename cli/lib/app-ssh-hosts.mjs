// What the CLI says about setting up a server through the Dure app's SSH host
// list. The desktop app owns that list: `dure client host add` adds to it, and
// every `--host` that takes an app SSH host ID reads from it through the
// running app.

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

/** The `dure --help` section that groups the commands that set up a server. */
export const SERVER_SETUP_HELP = `Set up a server over SSH (needs the Dure app on this computer; it keeps the SSH host list):
  dure client host add <SSH_CONFIG_ALIAS> [--name NAME] [--json]
  dure client host add --hostname HOST --user USER [--port PORT] [--identity-file PATH]
                                      Add an SSH host to the app; prints the host.id that --host takes
                                      and whether the server's host key is trusted
  dure backend install <ID> --host <APP_SSH_HOST_ID> [--allow-downgrade] [--json]
                                      Install this release's backend on that Linux host and add profile ID
  dure profiles add <ID> --host <APP_SSH_HOST_ID> [--json]
                                      Pin a Dure backend already running on that host as profile ID
  dure client project add [PATH] [--space ID_OR_NAME | --space-id ID] [--host ID]
                                      Add an app project, on that host with --host; creates no pane or worktree`;

/** What `dure client --help` says about `host add`. */
export const CLIENT_HOST_ADD_HELP = `Host add uses the app's durable SSH registration, so it needs the app running on this computer.
The returned host.id works with --host here and with dure profiles add and dure backend install.
An alias imports ~/.ssh/config. Explicit destinations use a key file or normal SSH authentication.
registration.trust says whether the server's host key is trusted: known, unknown, changed or
unchecked, with the fingerprint it showed to a handshake that logs in to nothing. Its advice is
for the person, with their one-time command for an unknown key; never accept a key yourself.
Registration creates no session. The first terminal open installs Hmux if it is missing.`;

const KEY_CHECK_STATES = new Set(["known", "unknown", "changed", "unchecked"]);
const UPDATE_FOR_KEY_CHECK = "This Dure app does not check a host's key when it adds it; update it.";
const ASK_THE_PERSON = "  Ask the person to do this; an agent never accepts a host key itself.";

/** The key check a `host add` receipt carries, or `unchecked` from an app
 * that sent none this CLI reads. */
export function hostKeyCheck(trust) {
  const said = trust?.state === "known" ? trust.fingerprint : trust?.advice;
  return KEY_CHECK_STATES.has(trust?.state) && typeof said === "string"
    ? trust
    : { state: "unchecked", advice: UPDATE_FOR_KEY_CHECK, detail: null };
}

/** Text from the app, on one terminal line. */
const printable = (text) => String(text).replace(/[\u0000-\u001f\u007f-\u009f]/g, " ");

/** The `host add` receipt as text: the Host's ID and what its key check found.
 * What a route printed is quoted apart from Dure's own words. */
export function formatHostRegistration({ host, created, trust }) {
  const key = trust.fingerprint ? ` (${printable(trust.keyType)} ${printable(trust.fingerprint)})` : "";
  return [
    `✓ SSH host ${created ? "registered" : "already registered"} → ${printable(host.id)}`,
    trust.state === "known"
      ? `  Its host key is trusted${key}.`
      : `  Host key ${trust.state}${key}: ${printable(trust.advice)}`,
    ...(typeof trust.detail === "string" ? [`  The route said: ${JSON.stringify(printable(trust.detail))}`] : []),
    ...(trust.state === "unknown" || trust.state === "changed" ? [ASK_THE_PERSON] : []),
  ].join("\n");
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
