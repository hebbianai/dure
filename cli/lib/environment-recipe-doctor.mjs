// `dure environment doctor`: checks a repository's VM environment recipe
// through the local backend's own lifecycle. A provisioning check creates,
// records and destroys an environment exactly as one made from the app, so
// the backend's persisted record and its destroy after a failed create
// cover the check too.

import { randomUUID } from "node:crypto";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { GIT_FOR_WINDOWS_MISSING } from "./backend-transport-error.mjs";
import { backendTransportErrorReport } from "./backend-transport.mjs";
import { runBoundedCommand } from "./bounded-command.mjs";
import { shortId } from "./short-id.mjs";

/** The backend's statuses while a lifecycle script runs. */
const PENDING = new Set(["creating", "suspending", "resuming", "destroying"]);
const POLL_MS = 2_000;
/** create and the destroy that follows a failed one have 30 minutes each. */
const SETTLE_DEADLINE_MS = 65 * 60_000;
const SSH_TIMEOUT_MS = 60_000;
const CONTRACT = "https://docs.dureai.dev/en/vm-environments#recipe-contract";

const LIFECYCLE = "(create|destroy|suspend|resume)";
/** What a backend code means for the person who wrote the recipe. */
const HINTS = [
  [/^environment_git_for_windows_missing$/u, () => GIT_FOR_WINDOWS_MISSING],
  [/^environment_project_(unavailable|invalid)$/u, () => "the project path is not an existing absolute directory"],
  [/^environment_recipe_unavailable$/u, () => "dure.environments.json can't be read"],
  [/^environment_recipe_invalid$/u, () =>
    "dure.environments.json breaks the recipe contract: its schemaVersion, its number of recipes, a recipe's id or " +
    "name, a missing create or destroy, or suspend without resume"],
  [/^environment_script_unavailable$/u, () =>
    "dure.environments.json or a script it names is missing, outside the project's files or not UTF-8 text"],
  [/^environment_script_outside_project$/u, () => "a script path leads outside the project"],
  [/^environment_script_invalid$/u, () =>
    "dure.environments.json or a script it names has an absolute or empty path, or is empty, too large or contains NUL"],
  [/^environment_recipe_too_large$/u, () => "the recipe's scripts together are over the contract's size limit"],
  [new RegExp(`^environment_${LIFECYCLE}_exit_signal$`, "u"), ([, action]) => `${action} was ended by a signal`],
  [new RegExp(`^environment_${LIFECYCLE}_exit_(\\d+)$`, "u"), ([, action, status]) =>
    `${action} exited with status ${status}; the recipe's private logs say why`],
  [new RegExp(`^environment_${LIFECYCLE}_process_exit$`, "u"), ([, action]) => `${action} ran past its time limit`],
  [new RegExp(`^environment_${LIFECYCLE}_std(out|err)_drain$`, "u"), ([, action]) =>
    `${action} exited, but a process it started still holds its output open: redirect a background process's output`],
  [/^environment_(\w+_)?output_limit$/u, () => "the script wrote more output than the contract allows"],
  [/^environment_result_invalid$/u, () =>
    "stdout must hold exactly one JSON object: schemaVersion 1, resourceId, and a connection with host, port, user " +
    "and an absolute projectRoot; keyPath, when given, is absolute, and userData is an object"],
  [/^environment_operation_interrupted$/u, () => "the backend stopped while the script ran"],
  [/^environment_busy$/u, () => "another lifecycle operation holds this environment"],
  [/^environment_store_full$/u, () => "the local backend keeps as many environment records as it can"],
  [/^environment_not_found$/u, () => "the backend no longer lists the environment"],
  [/^environment_doctor_deadline$/u, () => `it did not finish within ${SETTLE_DEADLINE_MS / 60_000} minutes`],
];

function hint(code) {
  for (const [pattern, explain] of HINTS) {
    const match = pattern.exec(code);
    if (match) return explain(match);
  }
  return "see the recipe contract";
}

class DoctorFailure extends Error {
  constructor(code) {
    super(code);
    this.code = code;
  }
}

/** A failed request as a step: the backend's code where it answered, or
 * the transport's own code and message where it did not. When a newer backend
 * names the refused recipe and field path (#2267), include them; older
 * backends keep the code's hint alone. */
function failedStep(step, error, extra = {}) {
  if (error instanceof DoctorFailure) return { step, ok: false, code: error.code, detail: hint(error.code), ...extra };
  const { error: reported } = backendTransportErrorReport(error);
  const code = reported.remoteCode ?? reported.code;
  const fieldPrefix = reported.field ? `${reported.field}: ` : "";
  const detail = reported.remoteCode ? `${fieldPrefix}${hint(code)}` : reported.message;
  return {
    step,
    ok: false,
    code,
    ...(reported.recipe ? { recipe: reported.recipe } : {}),
    ...(reported.field ? { field: reported.field } : {}),
    detail,
    ...extra,
  };
}

/** `ssh` and its remote command for one login to `connection`. Host keys go
 * only to `knownHostsFile`, a file of this check's own: the person's
 * known_hosts are neither read nor written, and the app asks about the key
 * when the environment is used. A returned `keyPath` is the only identity
 * offered, without the SSH config, whose `IdentityFile` lines would add
 * others; without one, the person's agent and config decide, as the recipe
 * contract says. No shared connection stands in for a login of its own. */
export function environmentSshArgv(connection, knownHostsFile) {
  const quoted = `'${connection.projectRoot.replaceAll("'", "'\\''")}'`;
  return [
    "ssh",
    ...(connection.keyPath ? ["-F", "none"] : []),
    "-o", "BatchMode=yes",
    "-o", "StrictHostKeyChecking=accept-new",
    "-o", `UserKnownHostsFile="${knownHostsFile}"`,
    "-o", "GlobalKnownHostsFile=/dev/null",
    "-o", "UpdateHostKeys=no",
    "-o", "CheckHostIP=no",
    "-o", "VerifyHostKeyDNS=no",
    "-o", "ControlPath=none",
    "-o", "ConnectTimeout=20",
    "-o", "ConnectionAttempts=1",
    "-o", "ClearAllForwardings=yes",
    "-o", "ForwardAgent=no",
    "-o", "ForwardX11=no",
    "-o", "PermitLocalCommand=no",
    "-o", "RequestTTY=no",
    "-o", "LogLevel=ERROR",
    ...(connection.keyPath ? ["-i", connection.keyPath, "-o", "IdentitiesOnly=yes"] : []),
    "-p", String(connection.port),
    "-l", connection.user,
    "--", connection.host,
    `test -d ${quoted}`,
  ];
}

function lastLine(text) {
  const line = text.split("\n").map((value) => value.trim()).filter(Boolean).at(-1) ?? "";
  // ssh's message goes to the person's terminal without its control bytes.
  return line.replace(/[\u0000-\u001f\u007f]/gu, "").slice(0, 300);
}

function address({ user, host, port }) {
  return `${user}@${host.includes(":") ? `[${host}]` : host}:${port}`;
}

/** Logs in once with the details create returned and looks for the guest's
 * project root, the folder the app opens once the environment runs. ssh
 * answers 255 for its own failures and the remote command's status for the
 * rest. */
export async function checkEnvironmentSsh(connection, { run = runBoundedCommand, signal } = {}) {
  let directory;
  try {
    directory = mkdtempSync(join(tmpdir(), "dure-environment-doctor-"));
    const result = await run(environmentSshArgv(connection, join(directory, "known_hosts")), {
      timeoutMs: SSH_TIMEOUT_MS, maxCaptureBytes: 64 * 1024, signal,
    });
    const where = address(connection);
    if (result.kind === "success") {
      return { step: "ssh", ok: true, detail: `logged in as ${where} and found ${connection.projectRoot}` };
    }
    if (result.kind === "nonzero" && Number.isInteger(result.code) && result.code !== 255) {
      return { step: "ssh", ok: false, code: "environment_doctor_project_root_missing",
        detail: `logged in as ${where}, but ${connection.projectRoot} is not a directory there` };
    }
    const reason = {
      aborted: "the check was stopped",
      timeout: `ssh did not finish in ${SSH_TIMEOUT_MS / 1_000} s`,
      unavailable: `ssh could not start${result.message ? `: ${result.message}` : ""}`,
    }[result.kind] ?? (lastLine(result.stderr ?? "") || "ssh could not log in");
    return { step: "ssh", ok: false, code: "environment_doctor_ssh_failed", detail: `${where}: ${reason}` };
  } finally {
    if (directory) rmSync(directory, { recursive: true, force: true });
  }
}

/** The environment's record once no lifecycle script runs for it. */
async function settle(id, { invoke, sleep, now }) {
  const deadline = now() + SETTLE_DEADLINE_MS;
  for (;;) {
    const { environments } = await invoke({ schemaVersion: 1, action: "list" });
    const environment = environments.find((candidate) => candidate.id === id);
    if (!environment) throw new DoctorFailure("environment_not_found");
    if (!PENDING.has(environment.status)) return environment;
    if (now() >= deadline) throw new DoctorFailure("environment_doctor_deadline");
    await sleep(POLL_MS);
  }
}

/** The command that destroys `id` by hand: exact for a record just read,
 * and through `list` where its revision may have moved since. */
function retryDestroy(id, revision) {
  return revision === undefined
    ? `dure environment list shows its revision; then dure environment destroy --id ${id} --revision REVISION`
    : `dure environment destroy --id ${id} --revision ${revision}`;
}

const stopped = (step) => ({ step, ok: false, code: "environment_doctor_stopped", detail: "the check was stopped" });

async function destroy(environment, context, report) {
  const { id } = environment;
  let settled;
  try {
    await context.invoke({ schemaVersion: 1, action: "transition", operation: "destroy", id,
      expectedRevision: environment.revision, idempotencyKey: `doctor-${randomUUID()}` });
    settled = await settle(id, context);
  } catch (error) {
    return report(failedStep("destroy", error, { environment: id, retry: retryDestroy(id) }));
  }
  if (settled.status === "destroyed") return report({ step: "destroy", ok: true, environment: id, detail: `${id} is destroyed` });
  const code = settled.error ?? "environment_destroy_failed";
  return report({ step: "destroy", ok: false, code, environment: id,
    detail: `${hint(code)}; its resources may remain`, retry: retryDestroy(id, settled.revision) });
}

/** A create that did not end running: the backend has already run destroy
 * unless the backend itself stopped meanwhile, which leaves it to us. */
async function failedCreate(environment, context, report) {
  const [createCode, cleanupCode] = (environment.error ?? "environment_create_failed").split("; ");
  const { id } = environment;
  if (createCode === "environment_result_invalid") {
    report({ step: "create", ok: true, environment: id, detail: "create exited with status 0" });
    report({ step: "result", ok: false, code: createCode, environment: id, detail: hint(createCode) });
  } else {
    report({ step: "create", ok: false, code: createCode, environment: id, detail: hint(createCode) });
  }
  if (environment.status === "destroyed") {
    report({ step: "destroy", ok: true, environment: id, detail: `ran after the failed create; ${id} is destroyed` });
  } else if (environment.status === "cleanup_failed") {
    const code = cleanupCode ?? createCode;
    report({ step: "destroy", ok: false, code, environment: id,
      detail: `ran after the failed create: ${hint(code)}; its resources may remain`, retry: retryDestroy(id, environment.revision) });
  } else {
    await destroy(environment, context, report);
  }
  return false;
}

/** Sends create, and once more with the same request ID when no answer came
 * back: a lost reply can hide an accepted create, which that ID finds. */
async function create(body, { invoke }) {
  try {
    return (await invoke(body)).environment;
  } catch (error) {
    if (backendTransportErrorReport(error).error.remoteCode) throw error;
    return (await invoke(body)).environment;
  }
}

async function provision(recipe, { projectPath }, context, report) {
  context.notice(`Provisioning ${recipe.id}: its create and destroy scripts run on this computer with your credentials.`);
  if (context.signal.aborted) return report(stopped("create"));
  const name = `Doctor check (${recipe.id})`;
  const requestId = `doctor-${randomUUID()}`;
  let environment;
  try {
    environment = await create({ schemaVersion: 1, action: "create", projectPath, recipeId: recipe.id,
      recipeDigest: recipe.digest, name, idempotencyKey: requestId }, context);
  } catch (error) {
    return report(failedStep("create", error, { requestId,
      retry: `dure environment list shows whether "${name}" started; destroy it with dure environment destroy --id ID --revision REVISION` }));
  }
  context.notice(`… create started ${shortId(environment.id)}; waiting for it to finish (Ctrl-C stops the check and destroys it)`);
  try {
    environment = await settle(environment.id, context);
  } catch (error) {
    return report(failedStep("create", error, { environment: environment.id, retry: retryDestroy(environment.id) }));
  }
  if (environment.status !== "running") return failedCreate(environment, context, report);
  report({ step: "create", ok: true, environment: environment.id, detail: `${environment.id} is running` });
  const { connection } = environment;
  report({ step: "result", ok: true, detail: `${address(connection)}${connection.keyPath ? ` with key ${connection.keyPath}` : ""}, ` +
    `project root ${connection.projectRoot}` });
  let login;
  try {
    login = context.signal.aborted ? stopped("ssh") : await context.checkSsh(connection, { signal: context.signal });
  } catch (error) {
    login = { step: "ssh", ok: false, code: "environment_doctor_ssh_failed",
      detail: `the login check could not run: ${error instanceof Error ? error.message : String(error)}` };
  }
  const ssh = report(login);
  const destroyed = await destroy(environment, context, report);
  return ssh && destroyed;
}

/** Provisions with Ctrl-C taken over: a first one stops the check at its
 * next step and destroy still runs; the listener then is gone, so a second
 * one ends the CLI and leaves the environment. */
async function provisionCheck(recipe, request, context, report) {
  const controller = new AbortController();
  const stop = () => {
    controller.abort();
    context.notice("Stopping: destroy runs once the current step ends. Press Ctrl-C again to leave the environment as it is.");
  };
  context.interrupts.once("SIGINT", stop);
  try {
    return await provision(recipe, request, { ...context, signal: controller.signal }, report);
  } finally {
    context.interrupts.off("SIGINT", stop);
  }
}

async function check(request, context, report) {
  let recipes;
  try {
    ({ recipes } = await context.invoke({ schemaVersion: 1, action: "recipes", projectPath: request.projectPath }));
  } catch (error) {
    return report(failedStep("recipes", error));
  }
  if (recipes.length === 0) {
    return report({ step: "recipes", ok: false, code: "environment_recipe_missing",
      detail: `${request.projectPath} has no dure.environments.json` });
  }
  report({ step: "recipes", ok: true, detail: `dure.environments.json has ${recipes.length} ` +
    `${recipes.length === 1 ? "recipe" : "recipes"}: ${recipes.map((recipe) => recipe.id).join(", ")}` });
  const selected = request.recipeId === null ? recipes : recipes.filter((recipe) => recipe.id === request.recipeId);
  if (selected.length === 0) {
    return report({ step: "recipe", ok: false, code: "environment_recipe_not_found", detail: `no recipe ${request.recipeId}` });
  }
  for (const recipe of selected) {
    report({ step: "recipe", ok: true, recipe: recipe.id, detail: `${recipe.name}, ${recipe.digest}, ` +
      `${recipe.canSuspend ? "with suspend and resume" : "create and destroy only"}` });
  }
  if (!request.provision) return true;
  if (selected.length > 1) {
    return report({ step: "recipe", ok: false, code: "environment_recipe_ambiguous",
      detail: "--provision checks one recipe: name it with --recipe" });
  }
  return provisionCheck(selected[0], request, context, report);
}

/** One line per step: its mark, name, code and what it means. The line
 * names the environment by its short ID, which --id takes; --json keeps the
 * whole one (#2924). */
function environmentDoctorLine({ step, ok, recipe, code, detail, retry, environment }) {
  const shown = (text) => (environment && typeof text === "string" ? text.replaceAll(environment, shortId(environment)) : text);
  return `${ok ? "✓" : "✗"} ${step}${recipe ? ` ${recipe}` : ""} — ${code ? `${code}: ` : ""}${shown(detail)}` +
    `${retry ? `\n    retry: ${shown(retry)}` : ""}`;
}

/**
 * Runs the check and prints it: a line per step as it ends, or with `json`
 * one report at the end. Notices about a running environment go to
 * `output`, or with `json` to `errorOutput`, so a CLI ended early still
 * names it. Answers whether every step passed.
 */
export async function runEnvironmentDoctor(request, {
  invoke, output, errorOutput, interrupts, checkSsh = checkEnvironmentSsh, sleep = delay, now = Date.now,
}) {
  const steps = [];
  const report = (step) => {
    steps.push(step);
    if (!request.json) output(environmentDoctorLine(step));
    return step.ok;
  };
  const notice = request.json ? errorOutput : output;
  const ok = await check(request, { invoke, checkSsh, sleep, now, notice, interrupts }, report);
  if (request.json) {
    output(JSON.stringify({ schemaVersion: 1, kind: "dure.environment.doctor", ok, projectPath: request.projectPath,
      recipeId: request.recipeId, provision: request.provision, steps }));
  } else {
    output(ok ? "Recipe check passed." : `Recipe check failed. The recipe contract: ${CONTRACT}`);
  }
  return ok;
}
