import { missingOptionValue } from "./option-value.mjs";
import { randomUUID } from "node:crypto";
import { backendRequestErrorReport } from "./backend-request-failure.mjs";
import { BackendTransportError, performBackendProfileRequest } from "./backend-transport.mjs";
import { runEnvironmentDoctor } from "./environment-recipe-doctor.mjs";
import { beginsWith, idBeginning, shortIds } from "./short-id.mjs";

const ENVIRONMENT_HELP = `dure environment — provision worktree compute from a repository recipe (Beta)

  dure environment list
  dure environment recipes --project PATH
  dure environment doctor --project PATH [--recipe ID] [--provision] [--json]
  dure environment create --project PATH --recipe ID --digest SHA256 --name NAME [--request-id KEY]
  dure environment suspend|resume|destroy --id ID --revision N [--request-id KEY]

--id takes an environment's whole ID, or 6 or more of the characters after env-.

Recipes run on the local backend.
Doctor checks the recipe file. With --provision it also runs create, logs in
over SSH with the details create returned, and runs destroy: with a cloud
provider that creates billed resources for the length of the check.
Create returns a durable pending record; use list to observe completion.
Destroy deletes provider resources, including files and running sessions.
Keep the same request ID when retrying an uncertain create.`;

// An environment's whole ID, as the backend issues it.
const ENVIRONMENT_ID = /^env-[0-9a-f]{64}$/u;

/** The beginning (short-id.mjs) of an environment's ID that `text` is, with
 * or without its `env-`; null for any other text. */
function environmentBeginning(text) {
  const beginning = idBeginning(text);
  return beginning && (beginning.kind === "" || beginning.kind === "env-") ? beginning : null;
}

// Each action's flags: a "value" flag takes the next argument, a "switch" none.
const TRANSITION_FLAGS = { "--id": "value", "--revision": "value", "--request-id": "value" };
const ACTION_FLAGS = {
  list: {},
  recipes: { "--project": "value" },
  doctor: { "--project": "value", "--recipe": "value", "--provision": "switch", "--json": "switch" },
  create: { "--project": "value", "--recipe": "value", "--digest": "value", "--name": "value", "--request-id": "value" },
  suspend: TRANSITION_FLAGS,
  resume: TRANSITION_FLAGS,
  destroy: TRANSITION_FLAGS,
};

function parseFlags(flags, rest) {
  const options = {};
  for (let index = 0; index < rest.length;) {
    const flag = rest[index];
    if (!Object.hasOwn(flags, flag) || Object.hasOwn(options, flag)) throw new Error(ENVIRONMENT_HELP);
    if (flags[flag] === "switch") {
      options[flag] = true;
      index += 1;
      continue;
    }
    if (rest[index + 1] === undefined) {
      throw new Error(missingOptionValue(flag, flag === "--project" ? "a project path" : undefined));
    }
    if (!rest[index + 1]) throw new Error(ENVIRONMENT_HELP);
    options[flag] = rest[index + 1];
    index += 2;
  }
  return options;
}

export function parseEnvironmentCommand(args, platform = process.platform) {
  const [action, ...rest] = args;
  if (!action || ["help", "--help", "-h"].includes(action)) return { action: "help" };
  if (!Object.hasOwn(ACTION_FLAGS, action)) throw new Error(ENVIRONMENT_HELP);
  const options = parseFlags(ACTION_FLAGS[action], rest);
  const base = { schemaVersion: 1 };
  if (action === "list") return { action, body: { ...base, action } };
  if (["recipes", "doctor", "create"].includes(action)) {
    const project = options["--project"] ?? "";
    const windowsPath = platform === "win32" && /^(?:[A-Za-z]:[\\/]|\\\\[^\\/]+[\\/][^\\/]+)/u.test(project);
    if (!project.startsWith("/") && !windowsPath) throw new Error(ENVIRONMENT_HELP);
    if (action === "recipes") return { action, body: { ...base, action, projectPath: options["--project"] } };
    if (action === "doctor") {
      return { action, projectPath: options["--project"], recipeId: options["--recipe"] ?? null,
        provision: options["--provision"] === true, json: options["--json"] === true };
    }
    if (!options["--recipe"] || !/^sha256:[0-9a-f]{64}$/u.test(options["--digest"] ?? "") || !options["--name"]?.trim()) throw new Error(ENVIRONMENT_HELP);
    return { action, body: { ...base, action, projectPath: options["--project"], recipeId: options["--recipe"],
      recipeDigest: options["--digest"], name: options["--name"], idempotencyKey: options["--request-id"] ?? randomUUID() } };
  }
  const revision = Number(options["--revision"]);
  if (!(ENVIRONMENT_ID.test(options["--id"] ?? "") || environmentBeginning(options["--id"])) || !/^[1-9][0-9]*$/u.test(options["--revision"] ?? "") || !Number.isSafeInteger(revision)) throw new Error(ENVIRONMENT_HELP);
  return { action, body: { ...base, action: "transition", operation: action, id: options["--id"],
    expectedRevision: revision, idempotencyKey: options["--request-id"] ?? randomUUID() } };
}

/** Sends one `workspace_environment.invoke` body to the local backend and
 * answers its result. The backend is resolved once, on the first request. */
function localEnvironmentInvoker(resolveBackend, requestBackend) {
  let backend;
  return async (body) => {
    backend ??= await resolveBackend({ backend: "local", backendSpecified: true });
    if (backend.error) throw backend.error;
    const response = await requestBackend(backend.profile, {
      operation: "workspace_environment.invoke", body,
      requiredCapabilities: ["workspace_environment.v1"],
    }, backend.transportOptions);
    return response.result;
  };
}

/** The whole ID of the environment `typed` names: itself when whole, else
 * the one that `list` gives whose ID begins with it (#2924). None or several
 * throw before anything is sent, as the backend refuses an ID it has not, so
 * a script reads one refusal for an unknown ID and an unknown beginning. */
async function wholeEnvironmentId(typed, invoke) {
  if (ENVIRONMENT_ID.test(typed)) return typed;
  const { environments = [] } = await invoke({ schemaVersion: 1, action: "list" });
  const beginning = environmentBeginning(typed);
  const fits = environments.filter(({ id }) => beginsWith(id, beginning));
  if (fits.length === 1) return fits[0].id;
  const show = shortIds(environments.map(({ id }) => id));
  const [code, remoteMessage] = fits.length === 0
    ? ["environment_not_found", `No environment's ID begins with ${typed}. dure environment list shows them.`]
    : ["environment_request_invalid", `${fits.length} environments' IDs begin with ${typed}. Retry with one of ` +
      `them: ${fits.map(({ id, name }) => `${show(id)} (${JSON.stringify(name)})`).join(", ")}.`];
  throw new BackendTransportError("backend_transport_remote_error", { details: { code, remoteMessage } });
}

/** `doctor` overrides the doctor's interrupts, stderr, login and clock in tests. */
export async function runEnvironmentCommand(args, {
  resolveBackend, requestBackend = performBackendProfileRequest,
  output = (text) => process.stdout.write(`${text}\n`), doctor = {},
}) {
  const command = parseEnvironmentCommand(args);
  if (command.action === "help") { output(ENVIRONMENT_HELP); return true; }
  const invoke = localEnvironmentInvoker(resolveBackend, requestBackend);
  if (command.action === "doctor") {
    return runEnvironmentDoctor(command, { invoke, output, interrupts: process,
      errorOutput: (text) => process.stderr.write(`${text}\n`), ...doctor });
  }
  const retry = command.body.idempotencyKey ? { requestId: command.body.idempotencyKey } : {};
  try {
    if (command.body.action === "transition") command.body.id = await wholeEnvironmentId(command.body.id, invoke);
    output(JSON.stringify({ ...(await invoke(command.body)), ...retry }));
    return true;
  } catch (error) {
    output(JSON.stringify({ ...backendRequestErrorReport(error), ...retry }));
    return false;
  }
}
