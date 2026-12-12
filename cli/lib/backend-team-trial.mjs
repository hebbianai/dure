import { backendRequestFailure } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { selectBackendProfileForRequest } from "./local-backend.mjs";

// `dure backend team-trial`: a maintainer offers team chat to this one
// computer for an internal trial, before any release offers it (#1286). It is
// left out of the CLI's help and the docs on purpose. The offer turns nothing
// on: the person does that in Settings.

const USAGE = "dure backend team-trial [offer|withdraw|status] [--json]";
const OFFER = { offer: true, withdraw: false, status: undefined };

const OFFERED_TEXT = `Team chat is now offered on this Mac, for an internal trial. It isn't a released feature.

  - Turn it on in Settings → Workspaces. Until then nothing changes.
  - Its keys stay in this Mac's login keychain until #1441 moves them to the one only Dure can open.
  - To take the offer back: dure backend team-trial withdraw
    That stops the link to teammates. Workspaces, keys and history stay.
`;
const ON_AGAIN_TEXT = "\nIt is on now, as it was chosen before.\n";
const WITHDRAWN_TEXT = `The trial offer is taken back, and team chat is off on this computer.
Teammates find it offline. Workspaces, keys and history stay.
`;

const REFUSALS = {
  team_trial_unavailable: "Only a release of Dure for macOS takes a trial offer. This build doesn't.",
  backend_operation_unsupported: "This computer's Dure backend is too old for the trial. Update Dure, then try again.",
  team_trial_not_local: "The trial is offered to this computer only, and this computer's own backend isn't the one in use.",
};

function standing({ offeredBy, on }) {
  if (!offeredBy) return "Team chat is not offered on this computer.\n";
  const by = offeredBy === "trial" ? "for an internal trial" : "by its Dure version";
  return `Team chat is offered on this computer ${by}, and is ${on ? "on" : "off"}.\n`;
}

function report(action, result) {
  if (action === "offer") return OFFERED_TEXT + (result.on ? ON_AGAIN_TEXT : "");
  // A build that offers it to everyone goes on offering it.
  return action === "withdraw" && !result.offeredBy ? WITHDRAWN_TEXT : standing(result);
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
    backend = await selectBackend({ cliScriptPath, environment: own });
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
    const { offeredBy, chosen, on } = result;
    stdout.write(
      opts.json
        ? `${JSON.stringify({ schemaVersion: 1, kind: "dure.backend.team_trial", ok: true, offeredBy, chosen, on })}\n`
        : report(action, result),
    );
    return 0;
  } catch (error) {
    // A backend's refusal comes inside the transport's error.
    const code = error?.details?.code ?? error?.code;
    const failure = Object.hasOwn(REFUSALS, code ?? "")
      ? { code, message: REFUSALS[code] }
      : backendRequestFailure(error, backend?.profile);
    if (opts.json) stdout.write(`${JSON.stringify({ schemaVersion: 1, kind: "dure.backend.team_trial", ok: false, error: failure })}\n`);
    else stderr.write(`\x1b[31m${failure.code}: ${failure.message}\x1b[0m\n`);
    return 2;
  }
}
