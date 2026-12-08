import { homedir } from "node:os";
import { backendRequestFailure } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { PROVIDERS } from "./contracts/provider-catalog.mjs";
import { formatRegisteredAccounts, readRegisteredAccounts } from "./recovery-accounts.mjs";

const REGISTER_OPERATION = "provider_credential_profile.register";
const PROFILE_DIRECTORY_NAME = /^[A-Za-z0-9_-]{1,160}$/u;
const HELP_ARGUMENTS = new Set(["help", "--help", "-h"]);
// A catalog entry's configEnv is what gives its provider separate accounts.
const ACCOUNT_PROVIDERS = Object.keys(PROVIDERS).filter((providerId) => PROVIDERS[providerId].configEnv);

export const ACCOUNTS_HELP = `dure accounts — list and register provider logins on a backend host

  dure accounts list [PROVIDER] [--backend ID] [--json]
  dure accounts register PROVIDER --dir NAME [--backend ID] [--json]

list shows each login registered on the backend once, with its account IDs,
whether a launch on that host finds it signed in, the usage last observed
there: each limit window, when it resets and how fast it fills, and whether no
agent has run on it through Dure yet. It is the view
dure recovery get PROVIDER prints; dure recovery help explains each field.
Without PROVIDER it lists every provider that has accounts: ${ACCOUNT_PROVIDERS.join(", ")}.
list --json returns providers, each {providerId, policy, loginsObserved,
registeredAccounts}, with registeredAccounts as in dure recovery get --json;
loginsObserved is false when the backend predates sign-in and usage checks.

register adds a login already signed in on the backend host. Sign in there
first, with the provider's own CLI pointed at a directory named
PROVIDER-something under that host's ~/.dure/accounts:

  mkdir -p ~/.dure/accounts/codex-work
  chmod 700 ~/.dure/accounts ~/.dure/accounts/codex-work
  CODEX_HOME=~/.dure/accounts/codex-work codex login --device-auth
  CLAUDE_CONFIG_DIR=~/.dure/accounts/claude-work claude auth login

Both folders must belong to the backend's user and be closed to other users.
Only sign in there: a Run links history, plugins and sessions into the folder
from the provider's own home (~/.codex, ~/.claude). A session started directly
in the folder leaves its own copies, and a Run then refuses the folder, naming
the ones to move out.
NAME is the directory name, not a path, and it is also the account ID, so
running the command again keeps the same ID. Without --backend either command
uses the default backend, normally local.

Use the ID with dure run --account ID or dure runs switch-account RUN --account
ID on the same backend. A directory the app already registered keeps its app
account ID; dure accounts list shows that ID.

Dure does not run the sign-in and never copies credentials between machines.
The desktop app on the backend's own computer lists a registered login once
its account settings, new-agent dialog or an agent's account menu opens.`;

function validProfileDirectory(providerId, directory) {
  const prefix = `${providerId}-`;
  return PROFILE_DIRECTORY_NAME.test(directory) && directory.startsWith(prefix) &&
    directory.length > prefix.length;
}

function signInLines(providerId, directory) {
  const path = `~/.dure/accounts/${directory}`;
  const provider = Object.hasOwn(PROVIDERS, providerId) ? PROVIDERS[providerId] : undefined;
  const login = provider?.remoteLoginCmd ?? provider?.loginCmd;
  return [`  mkdir -p ${path}`, `  chmod 700 ~/.dure/accounts ${path}`,
    ...(provider?.configEnv && login ? [`  ${provider.configEnv}=${path} ${login}`] : [])];
}

function registerGuidance({ remoteCode }, { providerId, directory }, backendId) {
  if (remoteCode === "provider_credential_profile_unavailable") {
    return [`Directory ${directory} is not ready on backend ${backendId}. It must exist under ` +
      "that host's ~/.dure/accounts, belong to the backend's user, and be closed to other users.",
    "On the backend host, sign in with the provider's own CLI, then run this command again:",
    ...signInLines(providerId, directory)].join("\n");
  }
  if (remoteCode === "provider_credential_profile_conflict") {
    return `${directory} is already registered differently on backend ${backendId}, usually ` +
      "because the app registered this directory under its own account ID. That account keeps " +
      `working; dure accounts list ${providerId} --backend ${backendId} shows its ID.`;
  }
  return undefined;
}

function registeredProfile(result, { providerId, directory }) {
  const profile = result?.profile;
  return result?.schemaVersion === 1 && profile?.schemaVersion === 1 &&
    profile.providerId === providerId && profile.referenceId === directory &&
    isDureDomainIdV1(profile.credentialGeneration);
}

/** Registers a directory the operator already signed in on the backend host.
 * This adapter sends names only: it owns no sign-in or credential bytes. The
 * backend validates the directory and keeps its generation. */
async function registerAccount({ providerId, directory, json }, { backend, requestBackend, output, refuse }) {
  const { result } = await requestBackend(backend.profile, {
    operation: REGISTER_OPERATION, requiredCapabilities: [REGISTER_OPERATION],
    body: { schemaVersion: 1, providerId, referenceId: directory, profileDirectoryName: directory },
  }, backend.transportOptions);
  if (!registeredProfile(result, { providerId, directory })) {
    return refuse({ code: "accounts_register_response_invalid",
      message: "The backend returned an invalid account registration." });
  }
  const backendId = backend.profile.id;
  output(json ? JSON.stringify(result) : [
    `Registered ${providerId} account ${directory} on backend ${backendId}.`,
    `Switch a Run to it: dure runs switch-account RUN --account ${directory} --backend ${backendId} --confirm-restart`,
  ].join("\n"));
  return true;
}

/** Shows the logins the backend registered for one provider, or for every
 * provider that has accounts, as the backend observes them on its host. */
async function listAccounts({ providerId, json }, { backend, requestBackend, output, refuse,
  environment, homeDirectory, now }) {
  const listings = await Promise.all((providerId ? [providerId] : ACCOUNT_PROVIDERS).map((id) =>
    readRegisteredAccounts({ providerId: id, backend, requestBackend, environment, homeDirectory })));
  if (listings.some(({ accounts }) => !accounts)) {
    return refuse({ code: "accounts_list_response_invalid",
      message: "The backend returned an invalid account list." });
  }
  output(json ? JSON.stringify({ schemaVersion: 1, kind: "dure.accounts.list", backend: backend.profile.id,
    providers: listings.map(({ providerId: id, policy, observed, accounts }) =>
      ({ providerId: id, policy, loginsObserved: observed, registeredAccounts: accounts })) })
    : formatRegisteredAccounts({ backend, listings, nowMs: now(), environment, homeDirectory }));
  return true;
}

/** Each action: its options besides --json, whether it names a provider, the
 * fields it adds to the command, how it runs and how its failure reads. */
const ACTIONS = {
  list: {
    options: ["--backend"], providerRequired: false, fields: () => ({}), run: listAccounts,
    failure: (_, backendId) => `Could not list accounts${backendId ? ` on backend ${backendId}` : ""}`,
  },
  register: {
    options: ["--dir", "--backend"], providerRequired: true, run: registerAccount,
    fields: (providerId, options) => {
      const directory = options["--dir"];
      if (directory === undefined) throw new Error(ACCOUNTS_HELP);
      if (!validProfileDirectory(providerId, directory)) {
        throw new Error(`--dir takes one directory name under the backend's accounts folder, ` +
          `such as ${providerId}-work, not a path. It must start with ${providerId}- and use only ` +
          "letters, digits, - and _.");
      }
      return { directory };
    },
    failure: ({ directory }) => `Could not register ${directory}`,
    guidance: registerGuidance,
  },
};

export function parseAccountsCommand(args) {
  const [action, ...rest] = args;
  if (!action || HELP_ARGUMENTS.has(action) || rest.some((value) => HELP_ARGUMENTS.has(value))) {
    return { action: "help" };
  }
  if (!Object.hasOwn(ACTIONS, action)) throw new Error(ACCOUNTS_HELP);
  const { options: allowed, providerRequired, fields } = ACTIONS[action];
  const providerId = rest[0]?.startsWith("--") ? undefined : rest.shift();
  if (providerId === undefined ? providerRequired : !isDureDomainIdV1(providerId)) {
    throw new Error(ACCOUNTS_HELP);
  }
  const options = {};
  let json = false;
  for (let index = 0; index < rest.length; index += 2) {
    const flag = rest[index];
    if (flag === "--json") {
      json = true;
      index -= 1;
      continue;
    }
    if (!allowed.includes(flag) || Object.hasOwn(options, flag) ||
        rest[index + 1] === undefined) throw new Error(ACCOUNTS_HELP);
    options[flag] = rest[index + 1];
  }
  return { action, providerId, ...fields(providerId, options), backend: options["--backend"], json };
}

/** Lists or registers provider logins on one backend. Sign-in itself stays
 * with the provider's own CLI on the backend host. */
export async function runAccountsCommand(args, {
  resolveBackend,
  requestBackend = performBackendProfileRequest,
  output = (text) => process.stdout.write(`${text}\n`),
  errorOutput = (text) => process.stderr.write(`${text}\n`),
  environment = process.env,
  homeDirectory = homedir(),
  now = Date.now,
}) {
  const command = parseAccountsCommand(args);
  if (command.action === "help") {
    output(ACCOUNTS_HELP);
    return true;
  }
  const action = ACTIONS[command.action];
  let backend;
  const refuse = (failure) => {
    const profile = backend?.profile;
    const guidance = action.guidance?.(failure, command, profile?.id);
    if (command.json) {
      output(JSON.stringify({ schemaVersion: 1, kind: "dure.accounts.error", action: command.action,
        complete: false, error: { ...failure, ...(profile ? { profileId: profile.id } : {}),
          ...(guidance ? { guidance } : {}) } }));
    } else errorOutput(guidance ?? `${action.failure(command, profile?.id)}: ${failure.message}`);
    return false;
  };
  try {
    backend = await resolveBackend({ backend: command.backend,
      backendSpecified: command.backend !== undefined });
    if (backend.error) throw backend.error;
    return await action.run(command, { backend, requestBackend, output, refuse, environment,
      homeDirectory, now });
  } catch (error) {
    return refuse(backendRequestFailure(error, backend?.profile));
  }
}
