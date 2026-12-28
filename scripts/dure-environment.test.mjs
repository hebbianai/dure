import { it as test } from "vitest";
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { existsSync } from "node:fs";
import { dirname } from "node:path";
import { BackendTransportError } from "../cli/lib/backend-transport-error.mjs";
import { parseEnvironmentCommand, runEnvironmentCommand } from "../cli/lib/environment-command.mjs";
import { checkEnvironmentSsh, environmentSshArgv } from "../cli/lib/environment-recipe-doctor.mjs";

test("mutations require exact revision or reviewed recipe digest", () => {
  for (const args of [["create", "--project", "/repo"], ["destroy", "--id", "env-" + "a".repeat(64)],
    ["list", "--backend", "remote"], ["recipes", "--project", "relative"]]) {
    assert.throws(() => parseEnvironmentCommand(args));
  }
  const command = parseEnvironmentCommand(["destroy", "--id", "env-" + "a".repeat(64), "--revision", "4", "--request-id", "stable"]);
  assert.equal(command.body.expectedRevision, 4);
  assert.equal(command.body.idempotencyKey, "stable");
});

test("--id takes the beginning of an environment's ID, as text shows it, and sends the whole ID (#2924)", async () => {
  const [vm, box, cloud] = ["4cce086b", "4cce08ff", "711e9f4d"].map((seed) => `env-${seed.repeat(8)}`);
  const environments = [{ id: vm, name: "vm", revision: 2 }, { id: box, name: "box", revision: 1 }, { id: cloud, name: "cloud", revision: 3 }];
  const destroy = async (id) => {
    const requests = [];
    const output = [];
    const ok = await runEnvironmentCommand(["destroy", "--id", id, "--revision", "3", "--request-id", "one"], {
      resolveBackend: async () => ({ profile: { id: "local" } }),
      requestBackend: async (_profile, request) => {
        requests.push(request.body);
        if (request.body.action === "list") return { result: { schemaVersion: 1, environments } };
        // The backend refuses an ID it has not.
        if (!environments.some(({ id }) => id === request.body.id)) {
          throw new BackendTransportError("backend_transport_remote_error", { details: { code: "environment_not_found",
            remoteMessage: "environment not found" } });
        }
        return { result: { schemaVersion: 1, ok: true } };
      },
      output: (line) => output.push(JSON.parse(line)),
    });
    return { ok, requests, report: output[0] };
  };
  for (const typed of ["711e9f", "env-711e9f4d", `env-${"711e9f4d".repeat(3)}`, cloud]) {
    const { ok, requests } = await destroy(typed);
    assert.equal(ok, true, typed);
    assert.deepEqual(requests.at(-1), { schemaVersion: 1, action: "transition", operation: "destroy", id: cloud,
      expectedRevision: 3, idempotencyKey: "one" });
    // A whole ID goes as typed, without the list.
    assert.equal(requests.length, typed === cloud ? 1 : 2, typed);
  }
  const several = await destroy("4cce08");
  assert.equal(several.ok, false);
  assert.deepEqual(several.report.error, { code: "backend_transport_remote_error", remoteCode: "environment_request_invalid",
    message: '2 environments\' IDs begin with 4cce08. Retry with one of them: 4cce086b ("vm"), 4cce08ff ("box").' });
  // A beginning that fits none is refused as the backend refuses an unknown whole ID.
  const none = await destroy("abcdef12");
  const unknown = await destroy(`env-${"abcdef12".repeat(8)}`);
  assert.deepEqual({ ...none.report, error: { ...none.report.error, message: "" } },
    { ...unknown.report, error: { ...unknown.report.error, message: "" } });
  assert.equal(none.report.error.remoteCode, "environment_not_found");
  assert.equal(none.report.error.message, "No environment's ID begins with abcdef12. dure environment list shows them.");
  // Neither beginning sent anything but the list.
  assert.deepEqual([...several.requests, ...none.requests].map(({ action }) => action), ["list", "list"]);
  // Fewer than 6, and another kind's ID, are no environment's beginning.
  for (const typed of ["711e9", "env-711e9", "agent-711e9f"]) {
    assert.throws(() => parseEnvironmentCommand(["destroy", "--id", typed, "--revision", "3"]), undefined, typed);
  }
});

test("routes to the local backend and returns retry identity on an uncertain result", async () => {
  const output = [];
  const args = ["create", "--project", "/repo", "--recipe", "vm", "--digest", "sha256:" + "b".repeat(64), "--name", "Task", "--request-id", "create-one"];
  const ok = await runEnvironmentCommand(args, {
    resolveBackend: async (selection) => { assert.deepEqual(selection, { backend: "local", backendSpecified: true }); return { profile: { id: "local" } }; },
    requestBackend: async (_profile, request) => { assert.equal(request.operation, "workspace_environment.invoke"); assert.equal(request.body.idempotencyKey, "create-one"); throw new Error("connection lost"); },
    output: (line) => output.push(JSON.parse(line)),
  });
  assert.equal(ok, false);
  assert.equal(output[0].requestId, "create-one");
});

test("doctor takes a project, an optional recipe and two switches", () => {
  assert.deepEqual(parseEnvironmentCommand(["doctor", "--project", "/repo"]),
    { action: "doctor", projectPath: "/repo", recipeId: null, provision: false, json: false });
  assert.deepEqual(parseEnvironmentCommand(["doctor", "--provision", "--project", "/repo", "--recipe", "lima", "--json"]),
    { action: "doctor", projectPath: "/repo", recipeId: "lima", provision: true, json: true });
  for (const args of [["doctor"], ["doctor", "--project", "repo"], ["doctor", "--project", "/repo", "--provision", "--provision"],
    ["doctor", "--project", "/repo", "--recipe"], ["doctor", "--project", "/repo", "--id", "x"],
    ["doctor", "--project", "/repo", "__proto__"], ["recipes", "--project", "/repo", "--provision"]]) {
    assert.throws(() => parseEnvironmentCommand(args), undefined, args.join(" "));
  }
});

const DIGEST = `sha256:${"c".repeat(64)}`;
const CONNECTION = { host: "127.0.0.1", port: 2222, user: "dure", keyPath: "/keys/id", projectRoot: "/home/dure/project" };

/** The backend's environment lifecycle, as `workspace_environment.invoke`
 * answers it: each script ends after one more list. */
function fakeBackend({ recipes = [{ id: "vm", name: "VM", digest: DIGEST, canSuspend: false }], create = "running",
  createError = null, destroy = "destroyed", refuse = {}, lostCreateReplies = 0 } = {}) {
  const calls = [];
  const environments = new Map();
  let lost = lostCreateReplies;
  const invoke = async (body) => {
    calls.push(body);
    const refusal = refuse[body.action === "transition" ? body.operation : body.action];
    if (refusal) throw new BackendTransportError("backend_transport_remote_error", { details: { code: refusal } });
    if (body.action === "recipes") return { schemaVersion: 1, proAvailable: true, recipes };
    if (body.action === "create") {
      let environment = [...environments.values()].find((candidate) => candidate.requestId === body.idempotencyKey);
      if (!environment) {
        environment = { id: `env-${"d".repeat(64)}`, requestId: body.idempotencyKey, revision: 1, status: "creating",
          error: null, connection: null, settle: () => Object.assign(environment, { revision: 2, status: create,
            error: createError, connection: create === "running" ? CONNECTION : null }) };
        environments.set(environment.id, environment);
      }
      // The backend accepts the create; only its reply can be lost.
      if (lost > 0) {
        lost -= 1;
        throw new BackendTransportError("backend_transport_timeout");
      }
      return { schemaVersion: 1, environment: { ...environment } };
    }
    if (body.action === "transition") {
      const environment = environments.get(body.id);
      assert.equal(body.expectedRevision, environment.revision);
      Object.assign(environment, { revision: environment.revision + 1, status: "destroying", error: null,
        settle: () => Object.assign(environment, { revision: environment.revision + 1, status: destroy,
          error: destroy === "destroyed" ? null : "environment_destroy_exit_1" }) });
      return { schemaVersion: 1, environment: { ...environment } };
    }
    const listed = [...environments.values()].map(({ settle, requestId, ...environment }) => ({ ...environment }));
    for (const environment of environments.values()) environment.settle?.();
    for (const environment of environments.values()) delete environment.settle;
    return { schemaVersion: 1, proAvailable: true, environments: listed };
  };
  return { calls, invoke, environments };
}

async function doctor(args, backend, { ssh = { step: "ssh", ok: true, detail: "logged in" }, interrupts = new EventEmitter(),
  onSsh } = {}) {
  const lines = [];
  const notices = [];
  const sshCalls = [];
  const ok = await runEnvironmentCommand(["doctor", "--project", "/repo", ...args], {
    resolveBackend: async () => ({ profile: { id: "local" } }),
    requestBackend: async (_profile, request) => {
      assert.equal(request.operation, "workspace_environment.invoke");
      assert.deepEqual(request.requiredCapabilities, ["workspace_environment.v1"]);
      return { result: await backend.invoke(request.body) };
    },
    output: (line) => lines.push(line),
    doctor: {
      interrupts, sleep: async () => {}, errorOutput: (line) => notices.push(line),
      checkSsh: async (connection, options) => { sshCalls.push(connection); onSsh?.(options); return ssh; },
    },
  });
  return { ok, lines, notices, sshCalls, actions: backend.calls.map((body) => body.operation ?? body.action) };
}

test("doctor without --provision validates the recipe file and runs no script", async () => {
  const backend = fakeBackend({ recipes: [{ id: "lima", name: "Lima", digest: DIGEST, canSuspend: true },
    { id: "docker", name: "Docker", digest: DIGEST, canSuspend: true }] });
  const interrupts = new EventEmitter();
  const invoke = backend.invoke;
  backend.invoke = async (body) => {
    assert.equal(interrupts.listenerCount("SIGINT"), 0, "Ctrl-C ends a check that runs no script");
    return invoke(body);
  };
  const { ok, lines, actions } = await doctor([], backend, { interrupts });
  assert.equal(ok, true);
  assert.deepEqual(actions, ["recipes"]);
  assert.match(lines[0], /^✓ recipes — dure\.environments\.json has 2 recipes: lima, docker$/u);
  assert.match(lines[1], /^✓ recipe lima — Lima, sha256:c+, with suspend and resume$/u);
  assert.equal(lines.at(-1), "Recipe check passed.");
});

test("doctor names what a refused recipe file breaks", async () => {
  const { ok, lines } = await doctor([], fakeBackend({ refuse: { recipes: "environment_recipe_invalid" } }));
  assert.equal(ok, false);
  assert.match(lines[0], /^✗ recipes — environment_recipe_invalid: dure\.environments\.json breaks the recipe contract/u);
  assert.match(lines.at(-1), /^Recipe check failed\. The recipe contract: https:/u);
  const missing = await doctor([], fakeBackend({ recipes: [] }));
  assert.equal(missing.ok, false);
  assert.match(missing.lines[0], /^✗ recipes — environment_recipe_missing: \/repo has no dure\.environments\.json$/u);
});

test("doctor --provision creates, logs in with the returned details and destroys", async () => {
  const backend = fakeBackend();
  const { ok, lines, notices, sshCalls, actions } = await doctor(["--provision", "--json"], backend);
  assert.equal(ok, true);
  assert.deepEqual(actions, ["recipes", "create", "list", "list", "destroy", "list", "list"]);
  assert.ok(notices.some((line) => line.startsWith("… create started dddddddd;")), "stderr names the environment");
  const create = backend.calls[1];
  assert.equal(create.recipeId, "vm");
  assert.equal(create.recipeDigest, DIGEST);
  assert.equal(create.name, "Doctor check (vm)");
  assert.match(create.idempotencyKey, /^doctor-[0-9a-f-]{36}$/u);
  assert.deepEqual(sshCalls, [CONNECTION]);
  assert.equal(lines.length, 1);
  const report = JSON.parse(lines[0]);
  assert.equal(report.kind, "dure.environment.doctor");
  assert.equal(report.ok, true);
  assert.deepEqual(report.steps.map(({ step, ok: passed }) => `${step}:${passed}`),
    ["recipes:true", "recipe:true", "create:true", "result:true", "ssh:true", "destroy:true"]);
  assert.match(report.steps[3].detail, /^dure@127\.0\.0\.1:2222 with key \/keys\/id, project root \/home\/dure\/project$/u);
  // --json keeps the whole ID that text shows by its beginning.
  const whole = `env-${"d".repeat(64)}`;
  assert.deepEqual(report.steps.find(({ step }) => step === "destroy"),
    { step: "destroy", ok: true, environment: whole, detail: `${whole} is destroyed` });
});

test("a failed create reports the backend's destroy and logs in nowhere", async () => {
  const backend = fakeBackend({ create: "destroyed", createError: "environment_create_exit_3" });
  const { ok, lines, sshCalls, actions } = await doctor(["--provision"], backend);
  assert.equal(ok, false);
  assert.deepEqual(sshCalls, []);
  assert.deepEqual(actions, ["recipes", "create", "list", "list"]);
  assert.ok(lines.includes("✗ create — environment_create_exit_3: create exited with status 3; the recipe's private logs say why"), lines.join("\n"));
  assert.ok(lines.includes("✓ destroy — ran after the failed create; dddddddd is destroyed"), lines.join("\n"));
});

test("a create whose output is not a result fails the result step, not create", async () => {
  const backend = fakeBackend({ create: "destroyed", createError: "environment_result_invalid" });
  const { ok, lines } = await doctor(["--provision"], backend);
  assert.equal(ok, false);
  assert.ok(lines.some((line) => line.startsWith("✓ create — create exited with status 0")), lines.join("\n"));
  assert.ok(lines.some((line) => line.startsWith("✗ result — environment_result_invalid: stdout must hold exactly one JSON object")));
  assert.ok(lines.some((line) => line.startsWith("✓ destroy — ran after the failed create")));
});

test("a failed cleanup after a failed create names the retry", async () => {
  const backend = fakeBackend({ create: "cleanup_failed", createError: "environment_create_exit_1; environment_destroy_exit_2" });
  const { ok, lines } = await doctor(["--provision"], backend);
  assert.equal(ok, false);
  assert.ok(lines.includes("✗ destroy — environment_destroy_exit_2: ran after the failed create: destroy exited with status 2; " +
    "the recipe's private logs say why; its resources may remain\n" +
    "    retry: dure environment destroy --id dddddddd --revision 2"), lines.join("\n"));
});

test("an interrupted create is destroyed by the doctor itself", async () => {
  const backend = fakeBackend({ create: "failed", createError: "environment_operation_interrupted" });
  const { ok, lines, actions } = await doctor(["--provision"], backend);
  assert.equal(ok, false);
  assert.deepEqual(actions, ["recipes", "create", "list", "list", "destroy", "list", "list"]);
  assert.ok(lines.some((line) => line.startsWith("✗ create — environment_operation_interrupted: the backend stopped")));
  assert.ok(lines.some((line) => line.startsWith("✓ destroy — dddddddd ")));
});

test("a failed login still destroys the environment", async () => {
  const backend = fakeBackend();
  const { ok, lines, actions } = await doctor(["--provision"], backend, {
    ssh: { step: "ssh", ok: false, code: "environment_doctor_ssh_failed", detail: "dure@127.0.0.1:2222: Permission denied (publickey)." },
  });
  assert.equal(ok, false);
  assert.deepEqual(actions.slice(-3), ["destroy", "list", "list"]);
  assert.ok(lines.includes("✗ ssh — environment_doctor_ssh_failed: dure@127.0.0.1:2222: Permission denied (publickey)."));
  assert.ok(lines.some((line) => line.startsWith("✓ destroy — dddddddd ")));
});

test("a create whose reply was lost is asked again with the same request ID", async () => {
  const backend = fakeBackend({ lostCreateReplies: 1 });
  const { ok, actions } = await doctor(["--provision"], backend);
  assert.equal(ok, true);
  assert.deepEqual(actions, ["recipes", "create", "create", "list", "list", "destroy", "list", "list"]);
  assert.equal(backend.calls[1].idempotencyKey, backend.calls[2].idempotencyKey);
  const unanswered = await doctor(["--provision", "--json"], fakeBackend({ lostCreateReplies: 2 }));
  assert.equal(unanswered.ok, false);
  const create = JSON.parse(unanswered.lines[0]).steps.at(-1);
  assert.equal(create.code, "backend_transport_timeout");
  assert.match(create.retry, /^dure environment list shows whether "Doctor check \(vm\)" started; destroy it with /u);
});

test("a login check that cannot run still destroys the environment", async () => {
  const backend = fakeBackend();
  const lines = [];
  const ok = await runEnvironmentCommand(["doctor", "--project", "/repo", "--provision"], {
    resolveBackend: async () => ({ profile: { id: "local" } }),
    requestBackend: async (_profile, request) => ({ result: await backend.invoke(request.body) }),
    output: (line) => lines.push(line),
    doctor: { interrupts: new EventEmitter(), sleep: async () => {}, checkSsh: async () => { throw new Error("no temporary folder"); } },
  });
  assert.equal(ok, false);
  assert.ok(lines.includes("✗ ssh — environment_doctor_ssh_failed: the login check could not run: no temporary folder"), lines.join("\n"));
  assert.ok(lines.some((line) => line.startsWith("✓ destroy — dddddddd ")), lines.join("\n"));
});

test("a failed destroy keeps the environment's retry in view", async () => {
  const backend = fakeBackend({ destroy: "cleanup_failed" });
  const { ok, lines } = await doctor(["--provision"], backend);
  assert.equal(ok, false);
  assert.ok(lines.includes("✗ destroy — environment_destroy_exit_1: destroy exited with status 1; the recipe's private logs say why; " +
    "its resources may remain\n    retry: dure environment destroy --id dddddddd --revision 4"), lines.join("\n"));
});

test("Ctrl-C during create skips the login and still destroys", async () => {
  const interrupts = new EventEmitter();
  const backend = fakeBackend();
  const invoke = backend.invoke;
  backend.invoke = async (body) => {
    if (body.action === "list" && interrupts.listenerCount("SIGINT") > 0) interrupts.emit("SIGINT");
    return invoke(body);
  };
  const { ok, lines, sshCalls, actions } = await doctor(["--provision"], backend, { interrupts });
  assert.equal(ok, false);
  assert.deepEqual(sshCalls, []);
  assert.deepEqual(actions.slice(-3), ["destroy", "list", "list"]);
  assert.ok(lines.some((line) => line.startsWith("Stopping: destroy runs once the current step ends.")));
  assert.ok(lines.includes("✗ ssh — environment_doctor_stopped: the check was stopped"));
  assert.equal(interrupts.listenerCount("SIGINT"), 0, "a second Ctrl-C ends the CLI as usual");
});

test("--provision checks exactly one recipe", async () => {
  const backend = fakeBackend({ recipes: [{ id: "a", name: "A", digest: DIGEST, canSuspend: false },
    { id: "b", name: "B", digest: DIGEST, canSuspend: false }] });
  const ambiguous = await doctor(["--provision"], backend);
  assert.equal(ambiguous.ok, false);
  assert.deepEqual(ambiguous.actions, ["recipes"]);
  assert.ok(ambiguous.lines.includes("✗ recipe — environment_recipe_ambiguous: --provision checks one recipe: name it with --recipe"));
  const unknown = await doctor(["--recipe", "c"], fakeBackend());
  assert.equal(unknown.ok, false);
  assert.ok(unknown.lines.includes("✗ recipe — environment_recipe_not_found: no recipe c"));
});

test("a refused create leaves nothing to destroy and keeps its request ID", async () => {
  const { ok, lines, actions } = await doctor(["--provision", "--json"], fakeBackend({ refuse: { create: "environment_store_full" } }));
  assert.equal(ok, false);
  assert.deepEqual(actions, ["recipes", "create"]);
  const create = JSON.parse(lines[0]).steps.at(-1);
  assert.equal(create.code, "environment_store_full");
  assert.match(create.requestId, /^doctor-/u);
});

test("the login keeps host keys out of the person's known_hosts and offers only the returned key", () => {
  const argv = environmentSshArgv({ ...CONNECTION, projectRoot: "/home/dure/it's here" }, "/tmp/check/known_hosts");
  const options = argv.flatMap((value, index) => (argv[index - 1] === "-o" ? [value] : []));
  for (const option of ["BatchMode=yes", "StrictHostKeyChecking=accept-new", 'UserKnownHostsFile="/tmp/check/known_hosts"',
    "GlobalKnownHostsFile=/dev/null", "UpdateHostKeys=no", "VerifyHostKeyDNS=no", "ControlPath=none",
    "ClearAllForwardings=yes", "ForwardAgent=no", "IdentitiesOnly=yes"]) {
    assert.ok(options.includes(option), option);
  }
  // The SSH config's IdentityFile lines would add keys beside the returned one.
  assert.deepEqual(argv.slice(0, 3), ["ssh", "-F", "none"]);
  assert.deepEqual(argv.slice(argv.indexOf("-i"), argv.indexOf("-i") + 2), ["-i", "/keys/id"]);
  assert.deepEqual(argv.slice(-7), ["-p", "2222", "-l", "dure", "--", "127.0.0.1", "test -d '/home/dure/it'\\''s here'"]);
  // Without a key the person's agent and config decide, as the recipe contract says.
  const agent = environmentSshArgv({ ...CONNECTION, keyPath: undefined }, "/tmp/k");
  assert.equal(agent.includes("-F"), false);
  assert.equal(agent.includes("-i"), false);
  assert.equal(agent.includes("IdentitiesOnly=yes"), false);
  assert.equal(agent.includes("ControlPath=none"), true);
});

test("the login's outcome names what went wrong and leaves no host-key file behind", async () => {
  const seen = [];
  const outcome = (result) => checkEnvironmentSsh(CONNECTION, { run: async (argv, options) => {
    const file = argv[argv.indexOf("StrictHostKeyChecking=accept-new") + 2].slice('UserKnownHostsFile="'.length, -1);
    assert.equal(existsSync(dirname(file)), true);
    seen.push(dirname(file));
    assert.equal(options.timeoutMs, 60_000);
    return result;
  } });
  assert.deepEqual(await outcome({ kind: "success", stdout: "", stderr: "" }),
    { step: "ssh", ok: true, detail: "logged in as dure@127.0.0.1:2222 and found /home/dure/project" });
  assert.equal((await outcome({ kind: "nonzero", code: 1, stdout: "", stderr: "" })).detail,
    "logged in as dure@127.0.0.1:2222, but /home/dure/project is not a directory there");
  assert.equal((await outcome({ kind: "nonzero", code: 255, stdout: "", stderr: "warning\ndure@127.0.0.1: Permission denied (publickey).\x1b[0m\n" })).detail,
    "dure@127.0.0.1:2222: dure@127.0.0.1: Permission denied (publickey).[0m");
  assert.equal((await outcome({ kind: "timeout", stdout: "", stderr: "" })).detail, "dure@127.0.0.1:2222: ssh did not finish in 60 s");
  for (const directory of seen) assert.equal(existsSync(directory), false);
});

test("doctor prints the exact recipe and field path from a newer backend, and keeps today's hint for older ones (#2267)", async () => {
  const runDoctor = async (details, json = false) => {
    const output = [];
    const ok = await runEnvironmentCommand(["doctor", "--project", "/repo", ...(json ? ["--json"] : [])], {
      resolveBackend: async () => ({ profile: { id: "local" } }),
      requestBackend: async () => {
        throw new BackendTransportError("backend_transport_remote_error", { details });
      },
      output: (line) => output.push(line),
    });
    return { ok, output };
  };

  const withField = await runDoctor({
    code: "environment_recipe_invalid",
    recipe: "gpu-box",
    field: "environments.gpu-box.resume",
  });
  assert.equal(withField.ok, false);
  assert.match(withField.output[0], /^✗ recipes gpu-box — environment_recipe_invalid: environments\.gpu-box\.resume: /);

  const withFieldJson = await runDoctor({
    code: "environment_script_unavailable",
    recipe: "ssh-host",
    field: "environments.ssh-host.create",
  }, true);
  assert.equal(withFieldJson.ok, false);
  const report = JSON.parse(withFieldJson.output[0]);
  assert.equal(report.steps[0].recipe, "ssh-host");
  assert.equal(report.steps[0].field, "environments.ssh-host.create");
  assert.match(report.steps[0].detail, /^environments\.ssh-host\.create: /);

  // Older backends send only the code and keep today's message unchanged.
  const older = await runDoctor({ code: "environment_recipe_invalid" });
  assert.equal(older.ok, false);
  assert.match(older.output[0], /^✗ recipes — environment_recipe_invalid: dure\.environments\.json breaks the recipe contract/);
});

test("environment commands keep Windows paths and explain a missing Git for Windows", async () => {
  const project = "C:\\My Project";
  assert.equal(parseEnvironmentCommand(["recipes", "--project", project], "win32").body.projectPath, project);
  assert.throws(() => parseEnvironmentCommand(["recipes", "--project", project], "linux"));
  assert.throws(() => parseEnvironmentCommand(["recipes", "--project", "C:relative"], "win32"));
  const code = "environment_git_for_windows_missing";
  const result = await doctor(["--provision"], fakeBackend({ refuse: { create: code } }));
  assert.equal(result.ok, false);
  assert.match(result.lines.join("\n"), /Git for Windows is missing, so install it to run this command\./u);
});
