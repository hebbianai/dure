import { missingOptionValue } from "./option-value.mjs";
import { homedir } from "node:os";
import { hostSignInLines } from "./accounts-by-hand.mjs";
import { listAccountAgents, readAccountSessions } from "./accounts-list-agents.mjs";
import { loginCodex } from "./accounts-login.mjs";
import { forgetAccount, forgetGuidance } from "./accounts-forget.mjs";
import { REMOVABLE_PROVIDERS, removeAccount, removeGuidance } from "./accounts-remove.mjs";
import { addAccount, requestRegistration, signInGuidance, terminalCodeReader } from "./accounts-sign-in.mjs";
import { showUsage, usageGuidance } from "./accounts-usage.mjs";
import { processInterrupt } from "./process-interrupt.mjs";
import { environmentValue } from "./program-launch.mjs";
import { backendUpdateAdvice } from "./backend-release-record.mjs";
import { backendRequestFailure } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { ACTIVE_PROVIDER_IDS, PROVIDERS } from "./contracts/provider-catalog.mjs";
import { SIGN_IN_ID, validAnswer, validProfileDirectory, validSignInName } from "./contracts/provider-sign-in.mjs";
import { formatRegisteredAccounts, onThisComputer, readRegisteredAccounts, SIGN_IN_PROVIDERS, wordList } from "./recovery-accounts.mjs";
import {
  CHANGEABLE_BY_OTHERS, CLOSE_TO_OTHERS, MULTIPLE_ACCOUNTS_UNSUPPORTED, ONE_SIGN_IN_ON_WINDOWS,
} from "./spawn-credential-refusal.mjs";

const HELP_ARGUMENTS = new Set(["help", "--help", "-h"]);
// A catalog entry's configEnv is what gives its provider separate accounts.
const ACCOUNT_PROVIDERS = ACTIVE_PROVIDER_IDS.filter((providerId) => PROVIDERS[providerId].configEnv);

export const ACCOUNTS_HELP = `dure accounts — manage provider logins and show their usage on a backend host

  dure accounts login codex [--device-auth]
  dure accounts add PROVIDER [--name NAME] [--backend ID] [--json]
  dure accounts add PROVIDER --sign-in SIGN_IN --code CODE [--backend ID] [--json]
  dure accounts list [PROVIDER] [--running] [--backend ID] [--json]
  dure accounts usage [PROVIDER] [--account ID] [--hours N] [--compare] [--backend ID] [--json]
  dure accounts register PROVIDER --dir NAME [--backend ID] [--json]
  dure accounts forget PROVIDER --account ID [--backend ID] [--json]
  dure accounts remove PROVIDER --account ID [--backend ID] [--json]

login runs Codex interactively on this computer, in CODEX_HOME or ~/.codex.
It opens a browser, or uses a device code with --device-auth or on a headless
host. When cli_auth_credentials_store is "file" or unset, Dure replaces the
file only after success. With "auto", "keyring", any other store or a linked
auth.json, Codex signs in directly and canceling may lose the previous login.
No backend is contacted and no account is registered.

add signs ${wordList(SIGN_IN_PROVIDERS, "or")} in on the backend's host, also over --backend from
another computer. The backend makes the folder PROVIDER-NAME under that host's
~/.dure/accounts (without --name, the first free PROVIDER-N; NAME takes
lowercase letters, digits, - and _), runs the provider's own sign-in there,
and prints its page: open it in any browser, on any device. Codex shows a code
to enter on that page. Claude's page shows a code after sign-in: paste it
where the command asks, or send it from another command while the first one
waits, with the --sign-in and --code the first one prints. Enter or send a
code only if you started the sign-in. Once the provider signed in, add
registers the folder and shows it as list does. The login stays in the
provider's files on the host; only the page, the codes and the provider's own
short status and failure lines reach this computer. Running add again with the
same --name signs that folder in again. When add ends before the sign-in does
(Ctrl-C, another signal, an error), it cancels the sign-in, and the backend
cancels one no command has followed for a minute.
add --json prints {stage: "waiting_for_person", signInId, url, code, caution,
expiresAt, ...} when the person has something to do, then the result.

list shows each login registered on the backend once, with its account IDs,
whether a launch on that host finds it signed in, the usage last observed
there: each limit window, when it resets and how fast it fills, and whether no
agent has run on it through Dure yet. It is the view
dure recovery get PROVIDER prints; dure recovery help explains each field.
Without PROVIDER it lists every provider that has accounts: ${ACCOUNT_PROVIDERS.join(", ")}.
list --json returns providers, each {providerId, policy, loginsObserved,
registeredAccounts}, with registeredAccounts as in dure recovery get --json;
loginsObserved is false when the backend predates sign-in and usage checks.

Each login shows its agents, running first, with the age and model of the
latest turn when known. --running keeps only agents with a confirmed live
session. The text counts any agents left out because their state is unknown.
The list covers the selected backend's Host. Agents in a provider's cloud
or on another Host remain unknown without a confirmed session.
In --json, each entry in agents keeps agentId and name, adds running
(true, false or null if unknown), latestTurnAtMs, latestTurnAgeMs and model,
and adds supersededBy with the current agent's name and ID when another live
agent continues an earlier run's conversation (a superseded record is marked
not running and omits the current holder's latest turn). Unknown times and
models are null.

usage counts calls and tokens in Claude and Codex logs on this backend for
the last 24 hours, or --hours 1 to 720. Newer hosts group agents across
logins. Each model shows the agent's share of recorded tokens on that
model and the fraction due to forks. Raw token counts cannot predict plan
consumption. --account shows one login. JSON includes the combined view in
agents and the login detail in rows.
Input excludes cached reads. --json also includes
cache writes when reported, exact counts and the first and last call times.
Where the logs distinguish them, each agent's total includes its own calls
and those of its forks. Unknown origins stay in the total. A registered
worker has its own row. --compare also shows the preceding span of the same
length. In --json, breakdown holds itself, forks and unknown, and previous
has its own rows, times and scan status.
Calls from a conversation left with /clear and calls by a removed agent
show as "Unknown agent". With --account, calls with an unknown login are
left out and counted separately in unknownAccountCalls. Use --account
default for the provider's own login. The CLI continues an unfinished scan
for up to about 30 seconds. In --json, resumable means another request
can continue the scan. If it cannot resume, try a shorter span with
--hours N. The longest span that fits depends on how much was logged.
Deleted logs and work on other computers are not counted.

register adds a login already signed in on the backend host, for a backend
that predates add or a provider add does not sign in. Sign in there first,
with the provider's own CLI pointed at a directory named PROVIDER-something
under that host's ~/.dure/accounts:

${hostSignInLines("codex", "codex-work").join("\n")}
${hostSignInLines("claude", "claude-work").at(-1)}

Both folders must belong to the backend's user and be closed to other users.
On Windows, use dure accounts add PROVIDER --name NAME instead.
Only sign in there: a Run links history, plugins and sessions into the folder
from the provider's own home (~/.codex, ~/.claude). A session started directly
in the folder leaves its own copies, and a Run then refuses the folder, naming
the ones to move out.
NAME is the directory name, not a path, and it is also the account ID, so
running the command again keeps the same ID. Without --backend either command
uses the default backend, normally local.
register --json prints {complete: true, backend, providerId, accountId, profile}
once the login is registered, or {complete: false, error} when it is not.

forget forgets one account ID on the backend and keeps the account's folder
with its sign-in, and any other ID the folder has. Agents already on the
account keep running on it; new agents, account switches and recovery no
longer take that ID. Forgetting an ID that is not registered changes nothing.
Registering or adding the folder again brings the account back.

remove removes a ${wordList(REMOVABLE_PROVIDERS, "or")} account, whose sign-in Dure keeps in
the account's own folder: the backend has the provider sign it out there,
then deletes the folder with its sign-in and forgets the account. ID is the
account ID dure accounts list shows, or the folder name.

Use the ID with dure run --account ID or dure runs switch-account RUN --account
ID on the same backend. A directory the app already registered keeps its app
account ID; dure accounts list shows that ID.

Dure never copies credentials between machines.
The desktop app on the backend's own computer lists a registered login once
you open Settings → Agents, the new-agent dialog or an agent's account menu.`;

function registerGuidance({ code, remoteCode }, { providerId, directory }, profile, platform) {
  const backendId = profile?.id;
  if ((remoteCode ?? code) === MULTIPLE_ACCOUNTS_UNSUPPORTED) {
    // This release knows more of Windows than the backend that refused.
    return PROVIDERS[providerId]?.accountsOnWindows
      ? `Backend ${backendId} predates several ${providerId} accounts on Windows. ${backendUpdateAdvice(profile)}.`
      : ONE_SIGN_IN_ON_WINDOWS;
  }
  if (remoteCode === CHANGEABLE_BY_OTHERS) {
    return `Other accounts on backend ${backendId}'s computer may change what ${directory} uses. ${CLOSE_TO_OTHERS}`;
  }
  // Its own sign-in would sign the person's own login in, not the folder's. On
  // Windows the steps by hand don't close the folder; Dure's sign-in does.
  if (remoteCode === "provider_credential_profile_unavailable" && (PROVIDERS[providerId]?.accountsThroughDure ||
    (platform === "win32" && profile && onThisComputer(profile)))) {
    return `Directory ${directory} is not ready on backend ${backendId}. Sign it in with Dure, which ` +
      `registers it too: dure accounts add ${providerId} --name ${directory.slice(providerId.length + 1)} ` +
      `--backend ${backendId}`;
  }
  if (remoteCode === "provider_credential_profile_unavailable") {
    return [`Directory ${directory} is not ready on backend ${backendId}. It must exist under ` +
      "that host's ~/.dure/accounts, belong to the backend's user, and be closed to other users.",
    "On the backend host, sign in with the provider's own CLI, then run this command again:",
    ...hostSignInLines(providerId, directory)].join("\n");
  }
  if (remoteCode === "provider_credential_profile_conflict") {
    return `${directory} is already registered differently on backend ${backendId}, usually ` +
      "because the app registered this directory under its own account ID. That account keeps " +
      `working; dure accounts list ${providerId} --backend ${backendId} shows its ID.`;
  }
  return undefined;
}

/** Registers a directory the operator already signed in on the backend host.
 * This adapter sends names only: it owns no sign-in or credential bytes. The
 * backend validates the directory and keeps its generation. */
async function registerAccount({ providerId, directory, json }, { backend, requestBackend, output, refuse }) {
  const result = await requestRegistration({ providerId, directory }, { backend, requestBackend });
  if (!result) {
    return refuse({ code: "accounts_register_response_invalid",
      message: "The backend returned an invalid account registration." });
  }
  const backendId = backend.profile.id;
  output(json ? JSON.stringify({ schemaVersion: 1, kind: "dure.accounts.register", complete: true,
    backend: backendId, providerId, accountId: directory, profile: result.profile }) : [
    `Registered ${providerId} account ${directory} on backend ${backendId}.`,
    `Switch a Run to it: dure runs switch-account RUN --account ${directory} --backend ${backendId} --confirm-restart`,
  ].join("\n"));
  return true;
}

/** Shows the logins the backend registered for one provider, or for every
 * provider that has accounts, as the backend observes them on its host. */
async function listAccounts({ providerId, json, runningOnly }, { backend, requestBackend, output, refuse,
  environment, homeDirectory, now, loadRegistry }) {
  const providers = providerId ? [providerId] : ACCOUNT_PROVIDERS;
  const [listings, sessions] = await Promise.all([
    Promise.all(providers.map((id) =>
      readRegisteredAccounts({ providerId: id, backend, requestBackend, environment, homeDirectory }))),
    readAccountSessions(backend, requestBackend, loadRegistry?.()),
  ]);
  if (listings.some(({ accounts }) => !accounts)) {
    return refuse({ code: "accounts_list_response_invalid",
      message: "The backend returned an invalid account list." });
  }
  const { unknown, timedOut } = await listAccountAgents(listings, { backend, requestBackend, runningOnly, now, sessions });
  const note = runningOnly && unknown
    ? `\nLeft out ${unknown} ${unknown === 1 ? "agent" : "agents"} because Dure couldn't tell whether they were running.` : "";
  output(json ? JSON.stringify({ schemaVersion: 1, kind: "dure.accounts.list", backend: backend.profile.id,
    providers: listings.map(({ providerId: id, policy, observed, accounts, result }) =>
      ({ providerId: id, policy, loginsObserved: observed, registeredAccounts: accounts,
        ...(result.accountKeeps && { accountKeeps: result.accountKeeps }) })) })
    : formatRegisteredAccounts({ backend, listings, nowMs: now(), environment, homeDirectory }) + note +
      (timedOut ? "\nSome turn times and models are missing. Running the command again usually shows them." : ""));
  return true;
}

const directoryOption = (option, providerId) => new Error(`${option} takes one directory name under ` +
  `the backend's accounts folder, such as ${option === "--dir" ? `${providerId}-work` : "work"}, not a ` +
  `path.${option === "--dir" ? ` It must start with ${providerId}- and use only letters,`
    : " It must use only lowercase letters,"} digits, - and _.`);

/** The account ID --account names. */
function accountField(_, options) {
  const accountId = options["--account"];
  if (accountId === undefined || !isDureDomainIdV1(accountId)) throw new Error(ACCOUNTS_HELP);
  return { accountId };
}

/** Each action: its options besides --json, whether it names a provider, the
 * fields it adds to the command, how it runs and how its failure reads. */
const ACTIONS = {
  add: {
    options: ["--name", "--sign-in", "--code", "--backend"], providerRequired: true, run: addAccount,
    fields: (providerId, options) => {
      const { "--name": name, "--sign-in": signInId, "--code": code } = options;
      const directory = name === undefined ? undefined : `${providerId}-${name}`;
      if (directory !== undefined && !(validSignInName(name) && validProfileDirectory(providerId, directory))) {
        throw directoryOption("--name", providerId);
      }
      // A code answers the one sign-in its ID names, which has its folder.
      if ((code === undefined) !== (signInId === undefined) || (code !== undefined &&
        (directory !== undefined || !SIGN_IN_ID.test(signInId) || !validAnswer(code)))) {
        throw new Error(ACCOUNTS_HELP);
      }
      return { directory, signInId, code };
    },
    failure: ({ providerId }) => `Could not sign ${providerId} in`,
    guidance: (failure, subject, profile) =>
      signInGuidance(failure, subject, profile) ?? registerGuidance(failure, subject, profile),
  },
  list: {
    options: ["--backend", "--running"], providerRequired: false, run: listAccounts,
    fields: (_, options) => ({ runningOnly: options["--running"] === true }),
    failure: (_, backendId) => `Could not list accounts${backendId ? ` on backend ${backendId}` : ""}`,
  },
  usage: {
    options: ["--account", "--hours", "--compare", "--backend"], providerRequired: false, run: showUsage,
    fields: (providerId, options) => {
      const hours = options["--hours"] ?? "24";
      if ((providerId && !["claude", "codex"].includes(providerId)) ||
          !/^[1-9]\d{0,2}$/u.test(hours) || Number(hours) > 720) throw new Error(ACCOUNTS_HELP);
      return { hours: Number(hours), compare: options["--compare"] === true,
        ...(options["--account"] !== undefined && accountField(providerId, options)) };
    },
    failure: () => "Could not read usage by agent",
    guidance: usageGuidance,
  },
  register: {
    options: ["--dir", "--backend"], providerRequired: true, run: registerAccount,
    fields: (providerId, options) => {
      const directory = options["--dir"];
      if (directory === undefined) throw new Error(ACCOUNTS_HELP);
      if (!validProfileDirectory(providerId, directory)) throw directoryOption("--dir", providerId);
      return { directory };
    },
    failure: ({ directory }) => `Could not register ${directory}`,
    guidance: registerGuidance,
  },
  forget: {
    options: ["--account", "--backend"], providerRequired: true, run: forgetAccount, fields: accountField,
    failure: ({ providerId, accountId }) => `Could not forget ${providerId} account ${accountId}`,
    guidance: forgetGuidance,
  },
  remove: {
    options: ["--account", "--backend"], providerRequired: true, run: removeAccount, fields: accountField,
    failure: ({ providerId, accountId }) => `Could not remove ${providerId} account ${accountId}`,
    guidance: removeGuidance,
  },
};

export function parseAccountsCommand(args) {
  const [action, ...rest] = args;
  if (!action || HELP_ARGUMENTS.has(action) || rest.some((value) => HELP_ARGUMENTS.has(value))) {
    return { action: "help" };
  }
  if (action === "login") {
    if (rest[0] !== "codex" || !(rest.length === 1 || (rest.length === 2 && rest[1] === "--device-auth"))) {
      throw new Error(ACCOUNTS_HELP);
    }
    return { action, deviceAuth: rest.length === 2 };
  }
  if (!Object.hasOwn(ACTIONS, action)) throw new Error(ACCOUNTS_HELP);
  const { options: allowed, providerRequired, fields } = ACTIONS[action];
  const providerId = rest[0]?.startsWith("--") ? undefined : rest.shift();
  if (providerId === undefined ? providerRequired : !isDureDomainIdV1(providerId)) {
    throw new Error(ACCOUNTS_HELP);
  }
  const options = {};
  let json = false;
  for (let index = 0; index < rest.length; index++) {
    const flag = rest[index];
    if (flag === "--json") {
      json = true;
      continue;
    }
    if (!allowed.includes(flag) || Object.hasOwn(options, flag)) throw new Error(ACCOUNTS_HELP);
    options[flag] = flag === "--running" || flag === "--compare" ? true : rest[++index];
    if (options[flag] === undefined) throw new Error(missingOptionValue(flag, flag === "--account" ? "an account ID" : undefined));
  }
  return { action, providerId, ...fields(providerId, options), backend: options["--backend"], json };
}

/** Only login runs here. All other actions belong to the selected backend. */
export async function runAccountsCommand(args, {
  resolveBackend,
  platform = process.platform,
  loadRegistry,
  requestBackend = performBackendProfileRequest,
  output = (text) => process.stdout.write(`${text}\n`),
  errorOutput = (text) => process.stderr.write(`${text}\n`),
  environment = process.env,
  homeDirectory = homedir(),
  now = Date.now,
  codeReader = terminalCodeReader(),
  onInterrupt = processInterrupt,
  sleep = (ms) => new Promise((resolve) => { setTimeout(resolve, ms); }),
}) {
  const command = parseAccountsCommand(args);
  if (command.action === "help") {
    output(ACCOUNTS_HELP);
    return true;
  }
  if (command.action === "login") {
    return loginCodex(command, { environment, homeDirectory, errorOutput, onInterrupt, sleep });
  }
  const action = ACTIONS[command.action];
  let backend;
  // `subject` is what the failure is about: the command, or the folder the
  // backend chose for it.
  const refuse = (failure, subject = command) => {
    const profile = backend?.profile;
    const guidance = action.guidance?.(failure, subject, profile, platform);
    if (command.json) {
      output(JSON.stringify({ schemaVersion: 1, kind: "dure.accounts.error", action: command.action,
        complete: false, error: { ...failure, ...(profile ? { profileId: profile.id } : {}),
          ...(guidance ? { guidance } : {}) } }));
    } else errorOutput(guidance ?? `${action.failure(subject, profile?.id)}: ${failure.message ?? failure.code}`);
    return false;
  };
  try {
    const windowsRegistration = command.action === "register" && platform === "win32" &&
      !PROVIDERS[command.providerId]?.accountsOnWindows;
    backend = await resolveBackend({ backend: command.backend,
      backendSpecified: command.backend !== undefined }, { recordedOnly: windowsRegistration });
    // Without a catalog or a selector, normal resolution would create the local backend.
    const wouldBootstrap = backend.error?.code === "backend_profiles_config_missing" &&
      command.backend === undefined && !environmentValue(environment, "DURE_BACKEND_PROFILE", platform);
    if (windowsRegistration && (wouldBootstrap || (backend.profile && onThisComputer(backend.profile)))) {
      return refuse({ code: MULTIPLE_ACCOUNTS_UNSUPPORTED, message: ONE_SIGN_IN_ON_WINDOWS });
    }
    if (backend.error) throw backend.error;
    return await action.run(command, { backend, requestBackend, output, errorOutput, refuse, environment,
      homeDirectory, now, codeReader, onInterrupt, sleep, loadRegistry });
  } catch (error) {
    const failure = backendRequestFailure(error, backend?.profile);
    if (command.action === "usage" && failure.code === "backend_transport_remote_error") {
      // Remote diagnostics can contain provider data.
      const { code, remoteCode } = failure;
      return refuse({ code, message: "The backend could not read usage.",
        ...(["provider_account_not_found", "backend_operation_unsupported", "account_usage_read_failed"].includes(remoteCode) &&
          { remoteCode }) });
    }
    return refuse(failure);
  }
}
