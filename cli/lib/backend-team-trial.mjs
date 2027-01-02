import { BACKEND_COMMANDS } from "./backend-commands-help.mjs";
import { backendRequestFailure } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { commandUsage } from "./command-help.mjs";
import { selectBackendProfileForRequest } from "./local-backend.mjs";
import { LOCAL_PROFILE_ID } from "./local-backend-profile.mjs";

// `dure backend team-trial`: a maintainer offers team chat to this one
// computer for an internal trial, before any release offers it (#1286). It is
// left out of the CLI's command listings and the docs on purpose. The offer
// turns nothing on: the person does that in Settings.

const USAGE = commandUsage(BACKEND_COMMANDS, "team-trial");
const OFFER = { offer: true, withdraw: false, status: undefined };

/** Ruled on #1682: a trial's keys are never brought along. */
const WONT_MOVE =
  "When Dure starts using the protected keychain, it stops hosting earlier trial workspaces. Create a new workspace and invite its members again. Don't keep anything in the trial that has to last.";

const offeredText = (on) => `Team chat is now offered on this Mac, for an internal trial. It isn't a released feature.

${
  on
    ? "  - It's on now: it was turned on here before, and is as it was. An open Dure app shows it once you open Settings."
    : "  - Nothing is on until it's turned on in Settings → Workspaces."
}
  - ${WONT_MOVE}
  - To take the offer back: dure backend team-trial withdraw
    That stops the link to teammates. Workspaces, keys and history stay.
`;
const WITHDRAWN_TEXT = `The trial offer is taken back, and team chat is off on this computer.
Teammates find it offline. Workspaces, keys and history stay.
An open Dure app stops reaching their workspaces within a minute.
`;

/** What the backend refused, in words, by what was asked of it. */
const REFUSALS = {
  phone_hub_not_hosted: "Dure's backend on this computer is still starting. Try again in a few seconds.",
  team_trial_unavailable: "Only a release of Dure for macOS takes a trial offer. This build doesn't.",
  backend_operation_unsupported: "This computer's Dure backend is too old for the trial. Update Dure, then try again.",
  team_trial_not_local: "The trial is offered to this computer only, and this computer's own backend isn't the one in use.",
};

const NOT_KEPT = {
  offer: "Dure couldn't save the offer on this computer. Free some disk space, then try again. To see how it stands: dure backend team-trial status",
  withdraw:
    "Dure couldn't save that the offer is taken back. It's off now, and Dure saves that as soon as it can. Until then it would come back when Dure's backend restarts, so free some disk space.",
};

function standing({ offeredBy, on, unsaved }) {
  const pending = unsaved ? "That isn't saved yet: until it is, it would come back when Dure's backend restarts. Free some disk space.\n" : "";
  if (!offeredBy) return `Team chat is not offered on this computer.\n${pending}`;
  const by = offeredBy === "trial" ? "for an internal trial" : "by its Dure version";
  const stands = `Team chat is offered on this computer ${by}, and is ${on ? "on" : "off"}.\n${pending}`;
  return offeredBy === "trial" ? `${stands}${WONT_MOVE}\n` : stands;
}

function report(action, result) {
  if (action === "offer") return offeredText(result.on);
  // A build that offers it to everyone goes on offering it.
  return action === "withdraw" && !result.offeredBy ? WITHDRAWN_TEXT : standing(result);
}

/** This computer's backend by its name, since the catalog's default may be
 * another's; set up where there is none yet. */
async function thisComputers(selectBackend, request) {
  try {
    return await selectBackend({ ...request, explicitId: LOCAL_PROFILE_ID });
  } catch (error) {
    if (error?.code !== "backend_profiles_config_missing") throw error;
    return await selectBackend(request);
  }
}

/** Runs the command and gives its exit code. `context`: the CLI's `fail` and
 * script path, and what a test puts in place of the rest. */
export async function runBackendTeamTrialCommand(
  opts,
  {
    cliScriptPath,
    fail,
    environment = process.env,
    requestBackend = performBackendProfileRequest,
    selectBackend = selectBackendProfileForRequest,
    stdout = process.stdout,
    stderr = process.stderr,
  },
) {
  const [action = "status", ...more] = opts.rest.slice(1);
  if (!Object.hasOwn(OFFER, action) || more.length > 0 || opts.backendSpecified) fail(`Usage: ${USAGE}`);
  let backend;
  try {
    // This computer's, whichever backend this shell is pointed at.
    const { DURE_BACKEND_PROFILE: _elsewhere, ...own } = environment;
    backend = await thisComputers(selectBackend, { cliScriptPath, environment: own });
    if (!backend.managedLocal) throw Object.assign(new Error("not local"), { code: "team_trial_not_local" });
    const offer = OFFER[action];
    const { result } = await requestBackend(
      backend.profile,
      {
        operation: "phone_hub.team_trial",
        requiredCapabilities: ["phone_hub.v1"],
        body: { schemaVersion: 1, ...(offer === undefined ? {} : { offer }) },
      },
      { ...backend.transportOptions },
    );
    const { offeredBy, chosen, on, unsaved = false } = result;
    stdout.write(
      opts.json
        ? `${JSON.stringify({ schemaVersion: 1, kind: "dure.backend.team_trial", ok: true, offeredBy, chosen, on, unsaved })}\n`
        : report(action, result),
    );
    return 0;
  } catch (error) {
    // A backend's refusal comes inside the transport's error.
    const code = error?.details?.code ?? error?.code;
    const said = code === "team_switch_not_kept" ? NOT_KEPT[action] : REFUSALS[code];
    const failure = said
      ? { code, message: said }
      : backendRequestFailure(error, backend?.profile);
    if (opts.json) stdout.write(`${JSON.stringify({ schemaVersion: 1, kind: "dure.backend.team_trial", ok: false, error: failure })}\n`);
    else stderr.write(`\x1b[31m${failure.code}: ${failure.message}\x1b[0m\n`);
    return 2;
  }
}
