import { randomUUID } from "node:crypto";
import { homedir } from "node:os";
import { backendRequestErrorReport } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { checkedIdempotencyKey } from "./cli-options.mjs";
import { missingOptionValue } from "./option-value.mjs";
import { formatRegisteredAccounts, readRegisteredAccounts } from "./recovery-accounts.mjs";
import { RECOVERY_BOUNDARY_CAPABILITY } from "./recovery-pin.mjs";
import { resolveRunAgent } from "./run-agent-selection.mjs";
import {
  RECOVERY_WAITS_BODY,
  RECOVERY_WAITS_CAPABILITY,
  RECOVERY_WAITS_OPERATION,
} from "./recovery-waits.mjs";

const RECOVERY_HELP = `dure recovery — automatic account recovery on the owning backend (Beta)

  dure recovery get PROVIDER [--backend ID] [--json]
  dure recovery put PROVIDER --enabled true|false --accounts JSON
                            --expected-revision N [--continue-after-reset true|false]
                            [--groups JSON] [--go-on-with JSON]
                            [--terminals-go-on-with JSON]
                            [--idempotency-key KEY] [--backend ID]
  dure recovery status AGENT [--backend ID]
  dure recovery waits [--backend ID]
  dure recovery observe --observations JSON [--backend ID]

AGENT is an Agent's name, project/name, Agent ID, Session ID or Run operation ID,
selected as dure runs selects it. A selector no Agent on the backend matches,
or that several match, is refused with the commands that select each candidate.

get lists each registered login once with its account IDs, its policy name,
for the local backend its profile directory, and what the backend observes on
its host, on any backend: "signed out" when a launch there finds no usable
login (for Claude, none stored or claude auth status reports it logged out or
past its time limit; for Codex, the app's latest check found it not signed
in) or when an agent's provider found the login's sign-in missing or expired
and neither a new sign-in nor a usage reading since shows it signed in again,
with the command that signs a local profile in again; and the usage the app
there last observed:
each limit window the provider reports, with its reset time (unknown until
observed; a window Dure does not know reads "another limit"), and a failed
latest check. A backend that predates this reports
neither. For Claude that includes each model's own weekly window (such as
"weekly Fable"); for Codex it adds the credit balance and available usage
resets. A 5h or weekly window also shows its pace once a tenth of it has
passed: the average rate since it began ("43%/day") and, when that rate fills
it before it resets, when ("full in 1d 7h"). The app checks each Claude and
Codex account about every 15 minutes while it runs, so a reading can trail
recent work, and a Codex account past its window can keep working while it
has credits. A Claude check reads the account's stored login and never asks
for a token itself: past the login's expiry the check fails until Claude Code
renews the login, when the account is next used on the backend's host or when
the app there asks it to (claude plugin list, at most every few hours, never
while Claude Code uses the login), and the last reading stays. Its row then says
how long the usage has not been checked, and the windows of the latest reading
that have reset since say when ("weekly limits reset 2h ago"), never a share,
since another device may have used the account: the weekly window alone once
the 5h one reset too, and a model's own window only if it was in use. A
backend that predates this reports no reset times.
"No agent has run on this account through Dure yet" marks a login no agent on
the backend ran on, as its records show: the provider may open there on a
one-time notice (a new default or an offer) that waits for a person.
IDs registered for the same login select the same credential. get --json
returns the policy, the registered profile handles and this summary as
registeredAccounts, where signedIn is true, false (signed out) or null (not
known), agentRan is true, false or null (a backend that predates it),
recoveryListed is true or false (whether the recovery list names the login)
or null (recovery switches no account), and usage holds fiveHour, weekly, modelWeekly ({model, usedPercent,
resetsAtMs, pace}), otherWindows ({name, usedPercent, resetsAtMs, pace}),
groupWindows (a window over one group of models, such as Antigravity's:
{group, window, usedPercent, resetsAtMs}) and resetWindows ({kind, name, resetAtMs}: a window of the last reading that has
reset since, kind fiveHour, weekly, modelWeekly or other, name its model or
window name), where pace is {percentPerHour, fillsAtMs} (fillsAtMs null when
the window resets first) or null. lastRenewal is the app's latest renewal of
an expired Claude login through Claude Code ({requestedAtMs, outcome: started,
renewed, stillExpired or failed, exitCode, error}) or null. It also carries
the backend's own logins list, each
window with the capturedAtMs of the reading it came from.
Other results are JSON. accounts is an ordered array of {profile, name}; copy
exact profiles from get --json.
Use revision 0 for a new policy. Only explicitly allowed accounts are used.
The list names the accounts that share agents both ways: recovery moves agents
on listed accounts, and on the provider's own login, among them. An agent on a
registered account the list leaves out stays on it (status shows held
"unlisted") unless dure runs recovery NAME on turned recovery on for it.
While recovery switches accounts, get marks each account the list leaves out
"not on the recovery list", and dure runs switch-account says so when it
moves an agent to one.
Recovery keeps an agent's work inside its boundary. A recovery group is a
closed boundary first: an account named in any group shares agents only with
accounts it stands in a group with, whatever their organizations or plans (so
grouping A and B keeps A off C and C off A and B, even when both are on
personal plans or in the same organization). Accounts in no group move only to
an account whose provider reports the same organization as the agent's own
account (Claude's organization, Codex's ChatGPT workspace), or between two
accounts on personal plans (Claude Free, Pro or Max; ChatGPT Free, Go, Plus or
Pro), which no company owns. An account on a team, enterprise, business or
education plan moves only within its own organization, and an organization or
plan the provider does not report counts as another organization. get shows
each account's organization and plan. Name groups with:
--groups '[{"name": "Both jobs", "accounts": ["ID", "default"]}]'
(each put states the groups; omitted means none; default is the provider's own
login). put warns when a group names an account that is not on --accounts.
Logins signed in to the same provider account and organization (including
default) count as that account when the provider reports them; a login whose
account or organization cannot be read does not count as inside a group.
A move recovery refuses leaves the agent on its account; status then shows
held "outside_group" (with heldDetail naming refused accounts and what each
account in the agent's group needs) or held "other_organization". dure run
--no-recovery, or dure runs recovery NAME off later, keeps one agent on its
account: status shows held "pinned".
An account kept for projects is never chosen automatically for another project.
When a project has an allowed account set (see dure projects accounts), only
that set counts for the project's agents: it replaces recovery groups and
same-organization rules, every registered account in the set counts as on the
recovery list for that project, and status shows held "project_accounts" when
no other account in the set can take the agent. Cross-provider moves still
require --go-on-with for that provider. Only the person in the Dure app can
widen a project's account set (this keeps agents to the rule; it doesn't
protect against a program that runs as your own user and changes Dure's files,
while a project's record can't be read its agents also don't retry after a
provider's passing error, and it does not cover an agent that sends text to an
agent of another project).
Whatever holds it, the agent waits for its limit to reset when
--continue-after-reset is on, and otherwise stops at the limit.
--continue-after-reset true (off unless given, so each put states it): when no
allowed account is available and the provider reported when its limit resets,
the backend continues the same request once, a few minutes after the reset.
A Chat agent uses the reset its failed turn reported (Claude); a terminal agent
uses the reset its login's usage meter last recorded and gets one prompt to
continue in the same terminal. If the limit still applies, recovery stops.
status then shows wait {agentId, attemptId, resumeAtMs} for a Chat or terminal
agent while it waits, and a Chat agent's recovery.resumeAtMs. waits lists every
agent on the backend that waits for a reset this way, with the same fields, and
every Claude terminal agent whose answer a lost connection or a provider error
cut off, which goes on by itself whatever --continue-after-reset says. The app
shows "Continues at ..." on these agents' rows and leaves them out of Needs
you, and dure ls shows it in CONTINUES. A person's input before then
takes over and ends the wait.
--go-on-with JSON, accounts of other providers in the form of --accounts (Codex
for Claude, Claude for Codex): at a usage limit, once no account of its own
provider is open, a Chat agent goes on there by itself as the same agent, within
the same organization rule, never from plan mode, and never on an account last
read used up. It works with --enabled false too.
Naming one account allows its provider: the accounts that provider's own
recovery switches between count too, not only the one named.
Set it only when the person asked for it: from then on conversations go to the
other provider without a question. An account in a recovery group goes to no
other provider by itself. get --json lists them as goOnWith; a put that leaves
the option out keeps them, and [] takes them back.
--terminals-go-on-with JSON is the same for terminal agents (Claude to Codex),
allowed apart from Chat agents and listed as terminalsGoOnWith: also set it only
when the person asked for it. It moves an agent that stops at a usage limit from
then on, never one that stopped earlier. While text the person has not sent
stands in its terminal, the move waits: status then shows held "unsent_text". A
put with --go-on-with alone also takes the accounts it removes there from
--terminals-go-on-with, so --go-on-with '[]' takes both back.
Joining a workspace does not register or offer personal accounts. Unknown usage
is eligible; optional observations contain {profile, usedPercent, observedAtMs}.
A terminal or Chat agent whose sign-in expired moves to the next allowed
account the same way, with no reset to wait for: with no account to move to,
recovery stops and the agent waits for someone to sign it in.
A terminal agent moved to another account gets one prompt to continue, which
names the account and organization it left and the ones it runs on now. It
also says that what its previous session still ran in the background
(background commands, subagents, workflows), a wakeup it had set and the
settings switched on for that session alone did not carry over, that prompts it
had scheduled may have come back, and that its transcripts stay at the same
paths. A script among that work may run on by itself: the move stops none, and
the prompt names each process that still runs, or says that Dure could not check.
Before switching, the backend also reads the usage the app last observed on
its host. An attempt skips a login the app or the provider reports signed out
(or past its time limit), a login an agent found signed out since its last
usage reading, a login whose own window for the agent's selected
model is used up and not yet reset, a login that signs in as the same provider
account as the agent's current login, and a target that fails to start, then
tries the next allowed account; each account is tried at most once per attempt.
Recovery tries logins with fresh readings before those with unknown usage.
Within each group it prefers an account the lead isn’t using, if another agent
started this Run and that account has real room. A login where another model's
own weekly limit is used up comes first for an agent whose model has none. It
then picks the login whose week ends soonest for what is left, and spreads
agents that move together; a login with little left comes later. Without weekly limits it picks the login
with the most headroom. Ties go by prior use by an agent and then policy order.
A failed or uncertain attempt is retained. Reading status never resends work.
For a manual same-conversation account change (Claude or Codex), use
dure runs switch-account <name-or-id> --account ACCOUNT; see dure runs --help.
The provider's default login on the backend needs no registration:
dure runs switch-account RUN --account default --confirm-restart.
Add a login signed in on the backend host with dure accounts register; see
dure accounts help.
Automatic recovery is opt-in and may require Dure Pro; a manual switch does not enable it.`;

export function parseRecoveryCommand(args) {
  const [action, ...rest] = args;
  if (!action || ["help", "--help", "-h"].includes(action))
    return { action: "help" };
  if (!["get", "put", "status", "waits", "observe"].includes(action))
    throw new Error(RECOVERY_HELP);
  const backendWide = action === "observe" || action === "waits";
  const target = backendWide ? undefined : rest.shift();
  if (!backendWide && (!target || target.startsWith("--")))
    throw new Error(RECOVERY_HELP);
  const options = {};
  let json = false;
  const allowed = [
    "--backend",
    ...(action === "put"
      ? ["--enabled", "--accounts", "--expected-revision", "--idempotency-key",
        "--continue-after-reset", "--groups", "--go-on-with", "--terminals-go-on-with"]
      : []),
    ...(action === "observe" ? ["--observations"] : []),
  ];
  for (let index = 0; index < rest.length; index += 2) {
    const flag = rest[index];
    if (flag === "--json") {
      json = true;
      index -= 1;
      continue;
    }
    if (!allowed.includes(flag) || Object.hasOwn(options, flag)) throw new Error(RECOVERY_HELP);
    if (rest[index + 1] === undefined) throw new Error(missingOptionValue(flag));
    const value = rest[index + 1];
    options[flag] = flag === "--idempotency-key" ? checkedIdempotencyKey(value.startsWith("--") ? "" : value) : value;
  }
  if (action === "get") return { action, providerId: target, backend: options["--backend"], json };
  let body;
  if (action === "put") {
    const revision = Number(options["--expected-revision"]);
    if (!["true", "false"].includes(options["--enabled"]) ||
        !["true", "false", undefined].includes(options["--continue-after-reset"]) ||
        !/^\d+$/u.test(options["--expected-revision"] ?? "") ||
        !Number.isSafeInteger(revision)) throw new Error(RECOVERY_HELP);
    const accounts = JSON.parse(options["--accounts"] ?? "null");
    const groups = JSON.parse(options["--groups"] ?? "[]");
    const goOnWith = JSON.parse(options["--go-on-with"] ?? "[]");
    const terminalsGoOnWith = JSON.parse(options["--terminals-go-on-with"] ?? "[]");
    if (![accounts, groups, goOnWith, terminalsGoOnWith].every(Array.isArray)) throw new Error(RECOVERY_HELP);
    body = {
      schemaVersion: 1, providerId: target, expectedRevision: revision,
      idempotencyKey: options["--idempotency-key"] ?? `recovery-${randomUUID()}`,
      enabled: options["--enabled"] === "true", accounts,
      // Each sent only when used, so a backend that predates it accepts the rest.
      ...(options["--continue-after-reset"] === "true" ? { continueAfterReset: true } : {}),
      ...(groups.length ? { groups } : {}),
      ...(options["--go-on-with"] === undefined ? {} : { goOnWith }),
      ...(options["--terminals-go-on-with"] === undefined ? {} : { terminalsGoOnWith }),
    };
  } else if (action === "observe") {
    const observations = JSON.parse(options["--observations"] ?? "null");
    if (!Array.isArray(observations)) throw new Error(RECOVERY_HELP);
    body = { schemaVersion: 1, observations };
  } else if (action === "waits") {
    body = RECOVERY_WAITS_BODY;
  }
  return {
    action, backend: options["--backend"], body, json,
    // status reads the Agent the selector resolves to on the selected backend.
    ...(action === "status" ? { selector: target } : {}),
    operation: action === "status" ? "agent_recovery.read"
      : action === "waits" ? RECOVERY_WAITS_OPERATION
      : `provider_recovery.${action === "observe" ? "observe_usage" : action}`,
    requiredCapabilities: action === "waits" ? [RECOVERY_WAITS_CAPABILITY]
      : ["account_recovery.v1",
        ...(body?.continueAfterReset ? ["account_recovery.continue_after_reset.v1"] : []),
        ...(body?.groups ? [RECOVERY_BOUNDARY_CAPABILITY] : []),
        ...(body?.goOnWith ? ["account_recovery.go_on_with.v1"] : []),
        ...(body?.terminalsGoOnWith ? ["account_recovery.terminals_go_on_with.v1"] : []),
        ...(namesClaude(body?.goOnWith) ? ["account_recovery.go_on_with.to_claude.v1"] : []),
        ...(namesClaude(body?.terminalsGoOnWith) ? ["account_recovery.terminals_go_on_with.to_claude.v1"] : [])],
  };
}

/** Whether agents going on with these accounts could go back to Claude Code. */
function namesClaude(accounts) {
  return Array.isArray(accounts) && accounts.some((account) => account?.profile?.providerId === "claude");
}

/** Warnings for accounts named in recovery groups that are not on the
 * recovery list (`default` is never on a recovery list and is excluded). */
function unlistedGroupAccountWarnings(accounts, groups) {
  if (!Array.isArray(groups) || groups.length === 0) return [];
  const listed = new Set(
    (Array.isArray(accounts) ? accounts : [])
      .map((entry) => entry?.profile?.referenceId)
      .filter((id) => typeof id === "string"),
  );
  const byAccount = new Map();
  for (const group of groups) {
    const groupName = typeof group?.name === "string" ? group.name : "";
    for (const id of Array.isArray(group?.accounts) ? group.accounts : []) {
      if (typeof id !== "string" || id === "default" || listed.has(id)) continue;
      const names = byAccount.get(id) ?? [];
      if (groupName && !names.includes(groupName)) names.push(groupName);
      byAccount.set(id, names);
    }
  }
  return [...byAccount.entries()].map(([id, names]) => {
    const label = names.map((name) => `"${name}"`).join(", ");
    return `Account ${id} in recovery group ${label} is not on the recovery list; automatic ` +
      "recovery won't move agents to it until it is added to --accounts.";
  });
}

export async function runRecoveryCommand(args, {
  resolveBackend,
  requestBackend = performBackendProfileRequest,
  loadRegistry = () => ({ state: "absent", agents: [] }),
  output = (text) => process.stdout.write(`${text}\n`),
  warn = (text) => process.stderr.write(`${text}\n`),
  environment = process.env,
  homeDirectory = homedir(),
  now = Date.now,
}) {
  const command = parseRecoveryCommand(args);
  if (command.action === "help") {
    output(RECOVERY_HELP);
    return true;
  }
  // Outside the try: the CLI's refusal to read the Agent list ends the command.
  const registry = command.action === "status" ? loadRegistry() : undefined;
  try {
    const backend = await resolveBackend({ backend: command.backend,
      backendSpecified: command.backend !== undefined });
    if (backend.error) throw backend.error;
    if (command.action !== "get") {
      let body = command.body;
      if (command.action === "status") {
        const resolved = await resolveRunAgent({ selector: command.selector, registry, backend, requestBackend,
          retry: (agentId) => ["recovery", "status", agentId, "--backend", backend.profile.id] });
        if (resolved.error) {
          output(JSON.stringify({ schemaVersion: 1, error: resolved.error }));
          return false;
        }
        body = { schemaVersion: 1, agentId: (resolved.run ?? resolved.agent).agentId };
      }
      const response = await requestBackend(backend.profile, {
        operation: command.operation, body,
        requiredCapabilities: command.requiredCapabilities,
      }, backend.transportOptions);
      let result = response.result;
      if (command.action === "put") {
        const backendChecked = Array.isArray(result?.warnings);
        const warnings = backendChecked
          ? result.warnings
          : unlistedGroupAccountWarnings(body.accounts, body.groups);
        if (warnings.length > 0) {
          const withWarnings = backendChecked ? result : { ...result, warnings };
          for (const line of warnings) warn(`Warning: ${line}`);
          output(JSON.stringify(withWarnings));
          return true;
        }
        if (backendChecked) {
          const { warnings: _empty, ...clean } = result;
          output(JSON.stringify(clean));
          return true;
        }
      }
      output(JSON.stringify(result));
      return true;
    }
    const listing = await readRegisteredAccounts({ providerId: command.providerId, backend,
      requestBackend, environment, homeDirectory });
    if (!listing.accounts) output(JSON.stringify(listing.result));
    else if (command.json) output(JSON.stringify({ ...listing.result, registeredAccounts: listing.accounts }));
    else output(formatRegisteredAccounts({ backend, listings: [listing], nowMs: now(), environment, homeDirectory }));
    return true;
  } catch (error) {
    output(JSON.stringify({ ...backendRequestErrorReport(error),
      ...(command.action === "put" ? { idempotencyKey: command.body.idempotencyKey } : {}) }));
    return false;
  }
}
