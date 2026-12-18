import { randomUUID } from "node:crypto";
import { backendRequestErrorReport } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { runEnvironmentDoctor } from "./environment-recipe-doctor.mjs";

const ENVIRONMENT_HELP = `dure environment — provision worktree compute from a repository recipe (Beta)

  dure environment list
  dure environment recipes --project PATH
  dure environment doctor --project PATH [--recipe ID] [--provision] [--json]
  dure environment create --project PATH --recipe ID --digest SHA256 --name NAME [--request-id KEY]
  dure environment suspend|resume|destroy --id ID --revision N [--request-id KEY]

Recipes run on the local backend.
Doctor checks the recipe file. With --provision it also runs create, logs in
over SSH with the details create returned, and runs destroy: with a cloud
provider that creates billed resources for the length of the check.
Create returns a durable pending record; use list to observe completion.
Destroy deletes provider resources, including files and running sessions.
Keep the same request ID when retrying an uncertain create.`;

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
    if (!rest[index + 1]) throw new Error(ENVIRONMENT_HELP);
    options[flag] = rest[index + 1];
    index += 2;
  }
  return options;
}

export function parseEnvironmentCommand(args) {
  const [action, ...rest] = args;
  if (!action || ["help", "--help", "-h"].includes(action)) return { action: "help" };
  if (!Object.hasOwn(ACTION_FLAGS, action)) throw new Error(ENVIRONMENT_HELP);
  const options = parseFlags(ACTION_FLAGS[action], rest);
  const base = { schemaVersion: 1 };
  if (action === "list") return { action, body: { ...base, action } };
  if (["recipes", "doctor", "create"].includes(action)) {
    if (!options["--project"]?.startsWith("/")) throw new Error(ENVIRONMENT_HELP);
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
  if (!/^env-[0-9a-f]{64}$/u.test(options["--id"] ?? "") || !/^[1-9][0-9]*$/u.test(options["--revision"] ?? "") || !Number.isSafeInteger(revision)) throw new Error(ENVIRONMENT_HELP);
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
    output(JSON.stringify({ ...(await invoke(command.body)), ...retry }));
    return true;
  } catch (error) {
    output(JSON.stringify({ ...backendRequestErrorReport(error), ...retry }));
    return false;
  }
}
