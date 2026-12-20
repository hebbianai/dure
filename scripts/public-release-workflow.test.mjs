import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { expect, test } from "vitest";
import YAML from "yaml";
import { isReleaseRunJob, RELEASE_RUN_JOBS } from "./lib/public-release-contract.mjs";
import {
  RELEASE_HOST_MAX_LOAD_PER_CORE,
  RELEASE_HOST_WAIT_MINUTES,
} from "./lib/release-host-admission.mjs";
import { parseForegroundPriorityCommand } from "./run-with-foreground-priority.mjs";

const workflow = YAML.parse(
  fs.readFileSync(".github/workflows/release.yml", "utf8"),
);
// Every job that runs on the selected signing runner.
const SIGNING_RUNNER_JOBS = ["verification", "host-preflight", "build", "linux-sign"];
const SELF_HOSTED_RUNNER = {
  group: "dure-release",
  labels: ["self-hosted", "macOS", "ARM64", "dure-release"],
};
const HOSTED_ONLY = "runner.environment == 'github-hosted'";
const CERTIFICATE_PRESENCE =
  "${{ secrets.APPLE_CERTIFICATE != '' && secrets.APPLE_CERTIFICATE_PASSWORD != '' }}";
const isCertificatePresenceCheck = (step) =>
  step.name === "Require the hosted signing certificate" &&
  step.if === HOSTED_ONLY &&
  JSON.stringify(step.env) === JSON.stringify({ CERTIFICATE_CONFIGURED: CERTIFICATE_PRESENCE });
const isCertificateImport = (step) =>
  step.name === "Import the signing certificate into a job keychain";
// Only a release whose source is main itself keeps compiled dependencies.
const RELEASE_OF_MAIN =
  "${{ contains(fromJSON('[\"main\", \"refs/heads/main\"]'), needs.source.outputs.source_ref) }}";
const RUST_CACHE = "Swatinem/rust-cache@";
const STORAGE_ADMISSION = `node scripts/run-with-build-storage.mjs --wait-minutes ${RELEASE_HOST_WAIT_MINUTES} full -- true`;

function runStep(run, env = {}) {
  return spawnSync("bash", ["--noprofile", "--norc", "-e", "-o", "pipefail", "-c", run], {
    env: { PATH: "/usr/bin:/bin", ...env },
    encoding: "utf8",
  });
}

test.each([true, false])(
  "full verification stages the native library before Cargo checks (input present: %s)",
  (inputPresent) => {
    const steps = workflow.jobs.verification.steps;
    const stage = steps.find((step) => step.name === "Stage macOS native library");
    expect(stage).toBeDefined();
    expect(steps.indexOf(stage)).toBeGreaterThan(
      steps.findIndex((step) => step.name === "Install pinned dependencies"),
    );
    expect(steps.indexOf(stage)).toBeLessThan(
      steps.findIndex((step) => step.run === "corepack pnpm verify:release"),
    );
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-native-"));
    try {
      const scripts = path.join(root, "scripts");
      const packageRoot = path.join(root, "node_modules", "serve-sim");
      const native = path.join(packageRoot, "dist", "native");
      fs.mkdirSync(scripts);
      fs.mkdirSync(native, { recursive: true });
      fs.copyFileSync("scripts/stage-mobile-runtime.mjs", path.join(scripts, "stage-mobile-runtime.mjs"));
      fs.writeFileSync(path.join(packageRoot, "package.json"), JSON.stringify({
        name: "serve-sim", type: "module", exports: { "./middleware": "./dist/middleware.mjs" },
      }));
      fs.writeFileSync(path.join(packageRoot, "dist", "middleware.mjs"), "");
      const source = path.join(native, "serve-sim-native.node");
      const bytes = Buffer.from([0, 1, 2, 127, 255]);
      if (inputPresent) fs.writeFileSync(source, bytes, { mode: 0o444 });
      const result = spawnSync(stage.run, {
        cwd: root,
        shell: true,
        env: { HOME: root, PATH: `${path.dirname(process.execPath)}${path.delimiter}${process.env.PATH}` },
        encoding: "utf8",
      });
      const library = path.join(root, "src-tauri", "resources", "mobile-runtime", "serve-sim-native.dylib");
      if (inputPresent) {
        expect(result.status, result.stderr).toBe(0);
        expect(fs.readFileSync(library)).toEqual(bytes);
        expect(fs.readFileSync(source)).toEqual(bytes);
        expect(fs.statSync(library).ino).not.toBe(fs.statSync(source).ino);
      } else {
        expect(result.status).not.toBe(0);
        expect(fs.existsSync(library)).toBe(false);
      }
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  },
);

test.each(["verification", "build"])(
  "initializes %s runner paths only after the job starts",
  (name) => {
    const job = workflow.jobs[name];
    const initialization = job.steps.find(
      (step) => step.name === "Isolate release tool state",
    );
    expect(initialization).toBeDefined();
    expect(JSON.stringify(job.env ?? {})).not.toContain("runner.");
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-workflow-env-"));
    try {
      const output = path.join(root, "environment");
      const runnerTemp = path.join(root, "runner temp");
      execFileSync(
        "bash",
        [
          "--noprofile",
          "--norc",
          "-e",
          "-o",
          "pipefail",
          "-c",
          initialization.run,
        ],
        {
          env: {
            PATH: "/usr/bin:/bin",
            RUNNER_TEMP: runnerTemp,
            GITHUB_ENV: output,
            GITHUB_RUN_ID: "123",
            GITHUB_RUN_ATTEMPT: "2",
          },
          encoding: "utf8",
        },
      );
      expect(fs.readFileSync(output, "utf8").trim().split("\n")).toEqual([
        `RUSTUP_HOME=${runnerTemp}/dure-rustup-home`,
        `NODE_COMPILE_CACHE=${runnerTemp}/dure-node-cache`,
        ...(name === "verification"
          ? [
              `HEBBIAN_CI_RUNNER_TEMP=${runnerTemp}`,
              `DURE_GHOSTTY_VT_CACHE_ROOT=${runnerTemp}/dure-ghostty-123-2`,
            ]
          : []),
      ]);
      expect(job.steps.indexOf(initialization)).toBeLessThan(
        job.steps.findIndex((step) =>
          step.uses?.startsWith("dtolnay/rust-toolchain@"),
        ),
      );
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  },
);

test("release admission is manual, canonical-main-only and read-only by default", () => {
  expect(Object.keys(workflow.on)).toEqual(["workflow_dispatch"]);
  expect(workflow.permissions).toEqual({ contents: "read" });
  expect(workflow.concurrency["cancel-in-progress"]).toBe(false);
  expect(workflow.jobs.source.if).toBe(
    "github.repository == 'hebbianai/dure' && github.ref == 'refs/heads/main'",
  );
  expect(workflow.on.workflow_dispatch.inputs.verification.default).toBe(
    "full",
  );
  expect(
    workflow.jobs.source.steps.find((step) => step.id === "admission").run,
  ).toBe('node scripts/release-public.mjs preflight "$RUNNER_TEMP/selection.json"');
  expect(workflow.on.workflow_dispatch.inputs.source_ref).toMatchObject({ default: "main", required: false });
  expect(workflow.on.workflow_dispatch.inputs).not.toHaveProperty("source_sha");
  const selection = workflow.jobs.source.steps.at(-1);
  expect(selection.with).toMatchObject({ name: "release-selection", path: "${{ runner.temp }}/selection.json" });
  expect(selection.with.overwrite).not.toBe(true);
});

test("self-hosted toolchain installs keep rustup away from the runner user's profiles", () => {
  for (const name of ["verification", "build"]) {
    const steps = workflow.jobs[name].steps;
    const isolate = steps.find((step) => step.name === "Isolate Cargo home");
    expect(isolate.env.HEBBIAN_CI_RUNNER_TEMP).toBe("${{ runner.temp }}");
    const toolchain = steps.find((step) =>
      step.uses?.startsWith("dtolnay/rust-toolchain@"),
    );
    expect(toolchain.env?.HOME).toBe(
      "${{ runner.temp }}/hebbian-rustup-profile-home",
    );
    expect(steps.indexOf(isolate)).toBeLessThan(steps.indexOf(toolchain));
  }
});

test("public PR checks remain on hosted runners with no signing secrets", () => {
  // Including the jobs of the local workflows it calls.
  const jobsOf = (file) =>
    Object.values(YAML.parse(fs.readFileSync(file, "utf8")).jobs).flatMap((job) =>
      job.uses ? jobsOf(job.uses.replace(/^\.\//, "")) : [job],
    );
  for (const job of jobsOf(".github/workflows/public-repository.yml")) {
    expect(JSON.stringify(job["runs-on"])).not.toContain("self-hosted");
    expect(JSON.stringify(job)).not.toContain("secrets.");
  }
  for (const name of SIGNING_RUNNER_JOBS) {
    // Linux signing needs no macOS; the source job picks its runner too.
    const output = name === "linux-sign" ? "linux_signing_runner" : "macos_runner";
    expect(workflow.jobs[name]["runs-on"]).toBe(
      `\${{ fromJSON(needs.source.outputs.${output}) }}`,
    );
    expect(workflow.jobs[name].needs).toContain("source");
    expect(workflow.jobs[name].environment).toBe("macos-release");
  }
});

test("a dispatch keeps the restricted self-hosted group unless it opts into the hosted runner", () => {
  expect(workflow.on.workflow_dispatch.inputs.macos_runner).toMatchObject({
    type: "choice",
    required: false,
    default: "self-hosted",
    options: ["self-hosted", "github-hosted"],
  });
  expect(workflow.jobs.source.outputs.macos_runner).toBe(
    "${{ steps.runner.outputs.labels }}",
  );
  expect(workflow.jobs.source.outputs.linux_signing_runner).toBe(
    "${{ steps.runner.outputs.linux_signing_labels }}",
  );
  const selection = workflow.jobs.source.steps.find((step) => step.id === "runner");
  expect(selection.env).toEqual({ MACOS_RUNNER: "${{ inputs.macos_runner }}" });
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-runner-"));
  try {
    const select = (runner) => {
      const output = path.join(root, `output-${runner}`);
      const summary = path.join(root, `summary-${runner}`);
      const result = runStep(selection.run, {
        MACOS_RUNNER: runner,
        GITHUB_OUTPUT: output,
        GITHUB_STEP_SUMMARY: summary,
      });
      const outputs = fs.existsSync(output)
        ? Object.fromEntries(
            fs.readFileSync(output, "utf8").trim().split("\n").map((line) => {
              const [name, ...value] = line.split("=");
              return [name, JSON.parse(value.join("="))];
            }),
          )
        : null;
      return { status: result.status, labels: outputs?.labels ?? null, linuxSigning: outputs?.linux_signing_labels ?? null };
    };
    // A hosted release signs its Linux packages on a hosted Linux VM instead of
    // queueing for another hosted macOS runner; the self-hosted group keeps the
    // updater key on its signing host.
    expect(select("github-hosted")).toEqual({ status: 0, labels: "macos-15", linuxSigning: "ubuntu-24.04" });
    expect(select("self-hosted")).toEqual({ status: 0, labels: SELF_HOSTED_RUNNER, linuxSigning: SELF_HOSTED_RUNNER });
    // A dispatch that predates the input, or omits it, selects the same group.
    expect(select("")).toEqual({ status: 0, labels: SELF_HOSTED_RUNNER, linuxSigning: SELF_HOSTED_RUNNER });
    expect(select("ubuntu-24.04")).toMatchObject({ status: 1, labels: null, linuxSigning: null });
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("a missing hosted certificate is refused before any version ref exists, from presence alone", () => {
  for (const name of ["verification", "host-preflight"]) {
    const steps = workflow.jobs[name].steps;
    const presence = steps.find((step) => step.name === "Require the hosted signing certificate");
    expect(isCertificatePresenceCheck(presence), name).toBe(true);
    expect(steps.indexOf(presence), name).toBe(0);
    expect(runStep(presence.run, { CERTIFICATE_CONFIGURED: "true" }).status).toBe(0);
    const refused = runStep(presence.run, { CERTIFICATE_CONFIGURED: "false" });
    expect(refused.status).toBe(1);
    expect(refused.stdout).toContain("APPLE_CERTIFICATE and APPLE_CERTIFICATE_PASSWORD are not configured");
  }
  expect(workflow.jobs.version.needs).toEqual(
    expect.arrayContaining(["verification", "host-preflight"]),
  );
});

test("only a hosted build imports the certificate, from the protected helper, and removes it after the DMG", () => {
  const steps = workflow.jobs.build.steps;
  const imports = steps.filter(isCertificateImport);
  expect(imports).toHaveLength(1);
  const [certificate] = imports;
  expect(certificate).toMatchObject({
    if: HOSTED_ONLY,
    env: {
      APPLE_CERTIFICATE: "${{ secrets.APPLE_CERTIFICATE }}",
      APPLE_CERTIFICATE_PASSWORD: "${{ secrets.APPLE_CERTIFICATE_PASSWORD }}",
    },
    run: "sh ../scripts/manage-hosted-signing-keychain.sh prepare",
  });
  const index = (name) => steps.findIndex((step) => step.name === name);
  // Dependency install scripts run before the identity exists. Between the
  // import and the build runs only the protected provisioning check, which
  // signs a throwaway probe with the identity (#1441).
  expect(steps.indexOf(certificate)).toBeGreaterThan(index("Install pinned dependencies"));
  expect(steps.indexOf(certificate)).toBe(index("Check the provisioning profile") - 1);
  expect(index("Check the provisioning profile")).toBe(index("Build signed and notarized beta") - 1);
  const removal = steps[index("Remove the job keychain")];
  expect(removal).toMatchObject({
    if: `always() && ${HOSTED_ONLY}`,
    "continue-on-error": true,
    run: "sh ../scripts/manage-hosted-signing-keychain.sh remove",
  });
  expect(steps.indexOf(removal)).toBeGreaterThan(index("Package the signed app into a DMG"));
  expect(steps.indexOf(removal)).toBeLessThan(steps.findIndex((step) => step.id === "assets"));
  for (const name of ["verification", "build"]) {
    const toolchain = workflow.jobs[name].steps.find(
      (step) => step.name === "Install the Ghostty VT proof toolchain",
    );
    expect(toolchain, name).toMatchObject({
      if: HOSTED_ONLY,
      run: "rustup toolchain install 1.85.0 --profile minimal",
    });
    // Tauri's beforeBuildCommand and the push gates call a bare `pnpm`.
    const jobSteps = workflow.jobs[name].steps;
    const corepack = jobSteps.find((step) => step.name === "Enable the pinned package manager");
    expect(corepack, name).toMatchObject({
      if: HOSTED_ONLY,
      // The build has the workflow's own commit beside the release's source.
      run: name === "build"
        ? "node ../scripts/ci-prepare-pnpm.mjs"
        : "node scripts/ci-prepare-pnpm.mjs || corepack enable",
    });
    expect(jobSteps.indexOf(corepack), name).toBeLessThan(
      jobSteps.findIndex((step) =>
        step.name === "Build signed and notarized beta" || step.run === "corepack pnpm verify:release",
      ),
    );
  }
});

test("full verification and owned target cleanup precede the independently validated tag", () => {
  expect(workflow.jobs.verification.if).toBe("inputs.verification == 'full'");
  expect(
    workflow.jobs.verification.steps.some(
      (step) => step.run === "corepack pnpm verify:release",
    ),
  ).toBe(true);
  const cleanup = workflow.jobs.verification.steps.at(-1);
  expect(cleanup).toMatchObject({
    if: "always()",
    run: "sh scripts/manage-ci-cargo-target.sh release",
  });
  expect(workflow.jobs.version.needs).toEqual([
    "source",
    "candidate",
    "verification",
    "host-preflight",
  ]);
  expect(workflow.jobs.version.if).toContain(
    "needs.candidate.result == 'success'",
  );
  expect(workflow.jobs.version.if).toContain(
    "needs.verification.result == 'success'",
  );
  expect(workflow.jobs.version.if).toContain(
    "needs.verification.result == 'skipped' && inputs.verification == 'emergency-0.2'",
  );
  expect(
    workflow.jobs.version.steps.find((step) => step.id === "version").run,
  ).toContain("release-public.mjs version");
  expect(workflow.jobs.version.steps.at(-1).run).toContain(
    "public-repository.yml --repo hebbianai/dure --ref",
  );
});

test("an emergency release approves and admits the signing host before any version ref exists", () => {
  const preflight = workflow.jobs["host-preflight"];
  expect(preflight.if).toBe("inputs.verification == 'emergency-0.2'");
  expect(preflight.needs).toEqual(["source", "candidate"]);
  expect(preflight["runs-on"]).toEqual(workflow.jobs.build["runs-on"]);
  expect(preflight.environment).toBe(workflow.jobs.build.environment);
  const runs = preflight.steps.map((step) => step.run ?? "");
  expect(runs).toContain(STORAGE_ADMISSION);
  expect(runs.join("\n")).not.toMatch(/tauri|cargo|pnpm|release-public/);
  const withoutPresence = preflight.steps.filter((step) => !isCertificatePresenceCheck(step));
  expect(withoutPresence).toHaveLength(preflight.steps.length - 1);
  expect(JSON.stringify({ ...preflight, steps: withoutPresence })).not.toMatch(
    /secrets\.|GH_TOKEN|github\.token/,
  );
  const build = workflow.jobs.build.steps.find(
    (step) => step.name === "Build signed and notarized beta",
  ).run;
  for (const check of preflight.steps
    .find((step) => step.name === "Check the signing host session")
    .run.trim()
    .split("\n"))
    expect(build).toContain(check);
  expect(workflow.jobs.version.needs).toContain("host-preflight");
  const admitted = (verification, verified, prepared) =>
    new Function(
      "needs",
      "inputs",
      "always",
      "cancelled",
      `return (${workflow.jobs.version.if.replaceAll("needs.host-preflight", 'needs["host-preflight"]')});`,
    )(
      {
        source: { result: "success" },
        candidate: { result: "success" },
        verification: { result: verified },
        "host-preflight": { result: prepared },
      },
      { verification },
      () => true,
      () => false,
    );
  expect(admitted("emergency-0.2", "skipped", "success")).toBe(true);
  for (const result of ["failure", "cancelled", "skipped"])
    expect(admitted("emergency-0.2", "skipped", result)).toBe(false);
  expect(admitted("full", "success", "skipped")).toBe(true);
  expect(admitted("full", "skipped", "success")).toBe(false);
  for (const result of ["failure", "cancelled"])
    expect(admitted("full", result, "skipped")).toBe(false);
});

test("keeps the selection and signed assets for the promotion and recovery window", () => {
  const upload = (job, prefix) =>
    workflow.jobs[job].steps.find(
      (step) =>
        step.uses?.startsWith("actions/upload-artifact@") &&
        step.with.name.startsWith(prefix),
    );
  expect(upload("source", "release-selection").with["retention-days"]).toBe(90);
  expect(upload("build", "release-assets-").with["retention-days"]).toBe(90);
});

test("the build removes only its own release checkout outputs after uploading", () => {
  const steps = workflow.jobs.build.steps;
  const cleanup = steps.at(-1);
  // On a hosted VM nothing is left behind, and the compiled dependencies are
  // saved from its Cargo targets after this step.
  expect(cleanup).toMatchObject({
    if: "always() && runner.environment != 'github-hosted'",
    "continue-on-error": true,
    "working-directory": "${{ github.workspace }}",
    env: { RELEASE_SHA: "${{ needs.version.outputs.release_sha }}" },
  });
  expect(steps.indexOf(cleanup)).toBeGreaterThan(
    steps.findIndex((step) => step.uses?.startsWith("actions/upload-artifact@")),
  );
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-release-cleanup-"));
  try {
    const workspace = path.join(root, "work", "dure", "dure");
    const source = path.join(workspace, "source");
    const lease = path.join(root, "work", "_hebbian-ci-targets-v1", "verify");
    const write = (file, body = "output") => {
      fs.mkdirSync(path.dirname(file), { recursive: true });
      fs.writeFileSync(file, body);
    };
    const env = { PATH: "/usr/bin:/bin", HOME: root };
    const git = (...args) =>
      execFileSync(
        "git",
        ["-C", source, "-c", "core.hooksPath=/dev/null", ...args],
        { env, encoding: "utf8" },
      ).trim();
    write(path.join(source, "package.json"), "{}\n");
    write(path.join(source, ".gitignore"), "target/\nnode_modules/\n");
    git("init", "-q");
    git("add", ".");
    git(
      "-c", "user.name=Release fixture", "-c", "user.email=release@example.test",
      "-c", "commit.gpgsign=false", "commit", "-qm", "release",
    );
    const outputs = [
      path.join(source, "src-tauri", "target", "release", "dure"),
      path.join(source, "hmux", "target", "release", "hmux"),
      path.join(source, "node_modules", ".modules.yaml"),
      path.join(source, "latest.json"),
    ];
    const outside = [
      path.join(workspace, "workflow-helper.mjs"),
      path.join(lease, "0123456789abcdef", "target", "release", "dure"),
    ];
    for (const file of [...outputs, ...outside]) write(file);
    const clean = (releaseSha) =>
      execFileSync(
        "bash",
        ["--noprofile", "--norc", "-e", "-o", "pipefail", "-c", cleanup.run],
        { cwd: workspace, env: { ...env, RELEASE_SHA: releaseSha }, encoding: "utf8" },
      );
    expect(clean("0".repeat(40))).toContain("No release checkout from this job");
    expect(outputs.every((file) => fs.existsSync(file))).toBe(true);
    clean(git("rev-parse", "HEAD"));
    expect(outputs.filter((file) => fs.existsSync(file))).toEqual([]);
    expect(outside.filter((file) => !fs.existsSync(file))).toEqual([]);
    expect(fs.readFileSync(path.join(source, "package.json"), "utf8")).toBe("{}\n");
    expect(git("status", "--porcelain", "--ignored")).toBe("");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("only the protected build step receives signing credentials and offers the Beta interface", () => {
  const build = workflow.jobs.build.steps.find(
    (step) => step.name === "Build signed and notarized beta",
  );
  expect(build.env).not.toHaveProperty("VITE_DURE_INTERFACE_MODE_POLICY");
  expect(build.run).toContain("node ../scripts/check-macos-signing.mjs");
  expect(build.run).toContain(
    "node scripts/run-with-build-storage.mjs full -- corepack pnpm tauri build --config src-tauri/tauri.beta.conf.json --bundles app",
  );
  // The bundler never packages the DMG here: see the dedicated step below.
  expect(build.run).not.toMatch(/--bundles\s+\S*dmg/);
  expect(build.env).not.toHaveProperty("TAURI_BUNDLER_DMG_IGNORE_CI");
  expect(build.env).not.toHaveProperty("APPLE_CERTIFICATE");
  expect(build.env).not.toHaveProperty("APPLE_CERTIFICATE_PASSWORD");
  const linuxSigning = workflow.jobs["linux-sign"].steps.find(
    (step) => step.name === "Sign the Linux packages",
  );
  // The step that publishes the version refs gets the tag deploy key and no
  // other secret (#1598).
  const tagPush = workflow.jobs.version.steps.find((step) => step.id === "version");
  expect(JSON.stringify(tagPush).match(/secrets\.\w+/g)).toEqual(["secrets.RELEASE_TAG_KEY"]);
  for (const [name, job] of Object.entries(workflow.jobs)) {
    for (const step of job.steps ?? []) {
      // Before the tag a job may learn only whether the certificate exists.
      if (name !== "build" && step !== linuxSigning && step !== tagPush && !isCertificatePresenceCheck(step))
        expect(JSON.stringify(step)).not.toContain("secrets.");
      if (!isCertificateImport(step))
        expect(JSON.stringify(step)).not.toMatch(/secrets\.APPLE_CERTIFICATE(?:_PASSWORD)? }}/);
      if (step !== build && step !== linuxSigning)
        expect(JSON.stringify(step)).not.toContain(
          "secrets.TAURI_SIGNING_PRIVATE_KEY",
        );
      if (step.uses) expect(step.uses).toMatch(/@[0-9a-f]{40}$/);
      if (step.uses?.startsWith("actions/checkout@"))
        expect(step.with["persist-credentials"]).toBe(false);
    }
  }
});

test("the signed build runs under the protected guard that keeps it out of background QoS", () => {
  const build = workflow.jobs.build.steps.find(
    (step) => step.name === "Build signed and notarized beta",
  );
  const lines = build.run.split("\n").filter((line) => /tauri build/.test(line));
  expect(lines).toHaveLength(1);
  // The guard comes from protected main, like every orchestration helper.
  expect(lines[0].trim()).toMatch(/^node \.\.\/scripts\/run-with-foreground-priority\.mjs /);
  const argv = execFileSync(
    "bash",
    ["--noprofile", "--norc", "-c", `set -- ${lines[0].trim().replace(/^node \S+ /, "")}; printf '%s\\n' "$@"`],
    { env: { PATH: "/usr/bin:/bin" }, encoding: "utf8" },
  ).trim().split("\n");
  expect(parseForegroundPriorityCommand(argv)).toEqual({
    label: "release build",
    command: "node",
    args: [
      "scripts/run-with-build-storage.mjs", "full", "--",
      "corepack", "pnpm", "tauri", "build", "--config", "src-tauri/tauri.beta.conf.json", "--bundles", "app",
    ],
  });
});

test.each(["build", "draft"])(
  "%s runs after an intentional verification skip only when its prerequisites succeed",
  (name) => {
    const job = workflow.jobs[name];
    // A status function opts out of GitHub's implicit success() over ancestors.
    // See https://docs.github.com/en/actions/how-tos/write-workflows/choose-what-workflows-do/use-jobs
    expect(job.if).toMatch(/always\(\)/);
    const evaluate = new Function(
      "needs",
      "always",
      "cancelled",
      `return (${job.if.replaceAll(/needs\.([a-z]+(?:-[a-z]+)+)/g, 'needs["$1"]')});`,
    );
    const dependencies = Array.isArray(job.needs) ? job.needs : [job.needs];
    // An entitled build, whose draft waits for every prerequisite.
    const needs = Object.fromEntries(
      dependencies.map((dependency) => [dependency, { result: "success", outputs: { entitled: "true" } }]),
    );
    expect(evaluate(needs, () => true, () => false)).toBe(true);
    expect(evaluate(needs, () => true, () => true)).toBe(false);
    for (const dependency of dependencies) {
      for (const result of ["failure", "cancelled", "skipped"]) {
        expect(evaluate({ ...needs, [dependency]: { ...needs[dependency], result } }, () => true, () => false)).toBe(false);
      }
    }
  },
);

test("draft recovery knows every job a release run lists, and no other", () => {
  // A job missing here makes recovery refuse every failed draft as an unexpected job.
  const called = {
    "linux-packages": ".github/workflows/linux-desktop-build.yml",
    launch: ".github/workflows/release-launch-check.yml",
  };
  const listed = Object.entries(workflow.jobs).flatMap(([key, job]) =>
    called[key]
      ? Object.entries(YAML.parse(fs.readFileSync(called[key], "utf8")).jobs).map(
          ([id, inner]) => `${key} / ${inner.name ?? id}`,
        )
      : [job.name ?? key],
  );
  for (const name of listed) expect(isReleaseRunJob(name), name).toBe(true);
  expect([...RELEASE_RUN_JOBS].sort()).toEqual(
    listed.filter((name) => !Object.keys(called).some((key) => name.startsWith(`${key} / `))).sort(),
  );
  expect(isReleaseRunJob("unreviewed")).toBe(false);
});

test("the workflow stops at immutable draft staging and never changes the client feed", () => {
  expect(workflow.jobs.draft.needs).toEqual(["source", "version", "build", "launch", "linux-packages", "linux-sign"]);
  const staging = workflow.jobs.draft.steps.find(
    (step) => step.name === "Reconcile only missing draft assets",
  );
  expect(staging.run).toContain("release-public.mjs stage");
  expect(JSON.stringify(workflow)).not.toContain("--clobber");
  const commands = Object.values(workflow.jobs).flatMap((job) =>
    (job.steps ?? []).map((step) => step.run ?? ""),
  );
  expect(
    commands.some((run) =>
      /(?:^|\n)\s*node scripts\/release-public\.mjs publish/.test(run),
    ),
  ).toBe(false);
  expect(JSON.stringify(workflow)).not.toContain("BETA_FEED_TOKEN");
});

test("separates protected workflow helpers from the immutable selected application checkout", () => {
  const checks = (name) => workflow.jobs[name].steps.filter((step) => step.uses?.startsWith("actions/checkout@"));
  for (const name of ["candidate", "version", "build", "linux-sign", "draft"]) {
    const [control, source] = checks(name);
    expect(control.with.ref).toBe("${{ github.sha }}");
    expect(control.with.path).toBeUndefined();
    expect(source.with.path).toBe("source");
    expect(source.with.ref).toBe(["candidate", "version"].includes(name)
      ? "${{ needs.source.outputs.source_sha }}" : "${{ needs.version.outputs.release_sha }}");
    expect(workflow.jobs[name].defaults.run["working-directory"]).toBe("source");
    for (const step of workflow.jobs[name].steps) {
      if (/node .*\/(?:release-public|prepare-release-candidate|validate-release-assets|build-latest-json|bundle-release-dmg|linux-release-packages|verify-release-state|run-with-foreground-priority)\.mjs/.test(step.run ?? ""))
        expect(step.run).toMatch(/node \.\.\/scripts\//);
    }
  }
  expect(checks("verification")[0].with.ref).toBe("${{ needs.source.outputs.source_sha }}");
  expect(checks("host-preflight")).toHaveLength(1);
  expect(checks("host-preflight")[0].with.ref).toBe("${{ github.sha }}");
  expect(workflow.jobs.candidate.env.RELEASE_SOURCE_SHA).toBe("${{ needs.source.outputs.source_sha }}");
  // The candidate steps from the newest published release that the admission read (#1598).
  expect(workflow.jobs.source.outputs.published_version).toBe("${{ steps.admission.outputs.published }}");
  expect(workflow.jobs.candidate.env.RELEASE_PUBLISHED_VERSION).toBe("${{ needs.source.outputs.published_version }}");
  expect(workflow.jobs.version.env.RELEASE_SOURCE_SHA).toBe("${{ needs.source.outputs.source_sha }}");
  // The tag is pushed with the release-tags environment's deploy key when it
  // exists; that environment and its key reach no other job (#1598).
  expect(workflow.jobs.version.environment).toBe("release-tags");
  expect(workflow.jobs.version.steps.find((step) => step.id === "version").env).toEqual({
    GH_TOKEN: "${{ github.token }}",
    RELEASE_TAG_KEY: "${{ secrets.RELEASE_TAG_KEY }}",
  });
  for (const [name, job] of Object.entries(workflow.jobs)) {
    if (name === "version") continue;
    expect(job.environment, name).not.toBe("release-tags");
    expect(JSON.stringify(job), name).not.toContain("RELEASE_TAG_KEY");
  }
  expect(JSON.stringify(workflow.jobs.version).match(/secrets\.\w+/g)).toEqual(["secrets.RELEASE_TAG_KEY"]);
  for (const file of fs.readdirSync(".github/workflows")) {
    if (file === "release.yml") continue;
    const text = fs.readFileSync(path.join(".github/workflows", file), "utf8");
    expect(text, file).not.toContain("release-tags");
    expect(text, file).not.toContain("RELEASE_TAG_KEY");
  }
  expect(workflow.jobs.draft.env.RELEASE_SOURCE_SHA).toBe("${{ needs.source.outputs.source_sha }}");
  expect(workflow.jobs.build.steps[0]["working-directory"]).toBe("${{ github.workspace }}");
});

test("the DMG is packaged from the signed app with layout retries, a plain fallback and kept logs", () => {
  const steps = workflow.jobs.build.steps;
  const build = steps.findIndex((step) => step.name === "Build signed and notarized beta");
  const dmg = steps.findIndex((step) => step.name === "Package the signed app into a DMG");
  const logs = steps[dmg + 1];
  expect(dmg).toBe(build + 1);
  expect(steps.findIndex((step) => step.id === "assets")).toBeGreaterThan(dmg + 1);
  expect(steps[dmg].env).toEqual({ APPLE_SIGNING_IDENTITY: "${{ secrets.APPLE_SIGNING_IDENTITY }}" });
  expect(steps[dmg].run).toBe(
    'node ../scripts/bundle-release-dmg.mjs --config src-tauri/tauri.beta.conf.json --sign --log-dir "$RUNNER_TEMP/dure-dmg-logs"',
  );
  expect(steps[dmg].if).toBeUndefined();
  // The packager never rebuilds, re-signs or re-notarizes the app, so it gets
  // neither the bundler nor the updater key nor notarization credentials.
  expect(JSON.stringify(steps[dmg])).not.toMatch(/tauri build|TAURI_SIGNING|APPLE_ID|APPLE_PASSWORD|APPLE_API/);
  expect(logs.uses).toMatch(/^actions\/upload-artifact@/);
  expect(logs.if).toBe("always()");
  expect(logs.with).toMatchObject({
    name: "release-dmg-logs-${{ needs.version.outputs.tag }}",
    path: "${{ runner.temp }}/dure-dmg-logs",
    "if-no-files-found": "ignore",
  });
  expect(logs.with["retention-days"]).toBeGreaterThanOrEqual(14);
  // Two layout attempts and the plain fallback may add about 18 minutes.
  expect(workflow.jobs.build["timeout-minutes"]).toBeGreaterThanOrEqual(120);
});

test("an overloaded signing host is refused before any version ref exists, never after", () => {
  const check = `node scripts/check-release-host.mjs --max-load-per-core ${RELEASE_HOST_MAX_LOAD_PER_CORE} --wait-minutes ${RELEASE_HOST_WAIT_MINUTES}`;
  for (const name of ["verification", "host-preflight"]) {
    const steps = workflow.jobs[name].steps;
    const refusal = steps.findIndex((step) => step.run === check);
    expect(refusal, name).toBeGreaterThan(
      steps.findIndex((step) => step.uses?.startsWith("actions/setup-node@")),
    );
    const heavy = steps.findIndex((step) =>
      /cargo|pnpm|tauri|run-with-build-storage/.test(step.run ?? "") || step.uses?.startsWith("dtolnay/"),
    );
    expect(refusal, name).toBeLessThan(heavy);
  }
  const preflight = workflow.jobs["host-preflight"].steps;
  expect(preflight.findIndex((step) => step.run === check)).toBeGreaterThan(
    preflight.findIndex((step) => step.name === "Check the signing host session"),
  );
  // A disposable hosted VM is never shared and its boot alone exceeds the
  // load limit; an unknown runner environment still gets both refusals.
  const selfHostedOnly = "runner.environment != 'github-hosted'";
  for (const name of ["verification", "host-preflight"])
    expect(workflow.jobs[name].steps.find((step) => step.run === check).if, name).toBe(selfHostedOnly);
  expect(
    preflight.find((step) => step.run === STORAGE_ADMISSION).if,
  ).toBe(selfHostedOnly);
  expect(preflight.find((step) => step.name === "Check the signing host session").if).toBeUndefined();
  // Each wait ends inside its own step deadline, and the job leaves room for
  // both waits next to the verification or the checks around them (#836).
  for (const [name, run] of [["verification", check], ["host-preflight", check], ["host-preflight", STORAGE_ADMISSION]]) {
    const step = workflow.jobs[name].steps.find((entry) => entry.run === run);
    expect(step["timeout-minutes"], `${name}: ${run}`).toBeGreaterThan(RELEASE_HOST_WAIT_MINUTES);
  }
  expect(workflow.jobs["host-preflight"]["timeout-minutes"]).toBeGreaterThanOrEqual(2 * RELEASE_HOST_WAIT_MINUTES + 5);
  expect(workflow.jobs.verification["timeout-minutes"]).toBeGreaterThanOrEqual(180 + RELEASE_HOST_WAIT_MINUTES);
  // After the tag exists a refusal would only burn the version; the DMG
  // packager waits for the load to drop instead.
  expect(workflow.jobs.build.steps.some((step) => /check-release-host/.test(step.run ?? ""))).toBe(false);
});

test("the release leases its signing host from pre-tag admission until a final job hands it back", () => {
  const selfHostedOnly = "runner.environment != 'github-hosted'";
  const holds = (name) => workflow.jobs[name].steps.filter((step) => /release-host-lease\.mjs hold /.test(step.run ?? ""));
  const ttl = (step) => Number(step.run.match(/--ttl-minutes (\d+)$/)[1]);
  for (const name of SIGNING_RUNNER_JOBS) {
    const steps = workflow.jobs[name].steps;
    const [hold, ...extra] = holds(name);
    expect(extra, name).toEqual([]);
    expect(hold.if, name).toBe(selfHostedOnly);
    // Protected helpers run from ../scripts wherever a job has both checkouts.
    expect(hold.run, name).toMatch(["build", "linux-sign"].includes(name)
      ? /^node \.\.\/scripts\/release-host-lease\.mjs hold --ttl-minutes \d+$/
      : /^node scripts\/release-host-lease\.mjs hold --ttl-minutes \d+$/);
    // The lease outlives its job, so it never lapses while the job still runs.
    expect(ttl(hold), name).toBeGreaterThanOrEqual(workflow.jobs[name]["timeout-minutes"] + 15);
    expect(steps.indexOf(hold), name).toBeGreaterThan(steps.findIndex((step) => step.uses?.startsWith("actions/setup-node@")));
    // Held before the job waits for the host, builds or downloads anything.
    const heavy = steps.findIndex((step) =>
      /check-release-host|run-with-build-storage|tauri build|pnpm/.test(step.run ?? "") ||
      step.uses?.startsWith("dtolnay/") || step.uses?.startsWith("actions/download-artifact@"));
    expect(steps.indexOf(hold), name).toBeLessThan(heavy);
  }
  const job = workflow.jobs["release-host"];
  expect(job.needs).toEqual(["source", ...SIGNING_RUNNER_JOBS]);
  expect(job["runs-on"]).toEqual(workflow.jobs.build["runs-on"]);
  expect(job.environment).toBeUndefined();
  expect(JSON.stringify(job)).not.toMatch(/secrets\.|GH_TOKEN|github\.token/);
  expect(job.steps.filter((step) => step.uses?.startsWith("actions/checkout@")).map((step) => step.with.ref)).toEqual(["${{ github.sha }}"]);
  expect(job.steps.at(-1).run).toBe("node scripts/release-host-lease.mjs release");
  const runs = (sourceResult, results, macosRunner = "self-hosted") => new Function(
    "needs", "inputs", "always", "cancelled",
    `return (${job.if.replaceAll(/needs\.([a-z]+(?:-[a-z]+)+)/g, 'needs["$1"]')});`,
  )(
    { source: { result: sourceResult }, ...Object.fromEntries(SIGNING_RUNNER_JOBS.map((name) => [name, { result: results }])) },
    { macos_runner: macosRunner },
    () => true,
    () => results === "cancelled",
  );
  for (const results of ["success", "failure", "cancelled", "skipped"]) expect(runs("success", results), results).toBe(true);
  expect(runs("failure", "skipped")).toBe(false);
  expect(runs("success", "success", "github-hosted")).toBe(false);
});

const linuxWorkflow = YAML.parse(
  fs.readFileSync(".github/workflows/linux-desktop-build.yml", "utf8"),
);
const evaluateIf = (expression, needs, vars = {}) =>
  new Function(
    "needs",
    "vars",
    "always",
    "cancelled",
    `return (${expression.replaceAll(/needs\.([a-z]+(?:-[a-z]+)+)/g, 'needs["$1"]')});`,
  )(needs, vars, () => true, () => false);

test("Linux packages stay off until the repository variable switches them on", () => {
  const packages = workflow.jobs["linux-packages"];
  expect(packages.needs).toEqual(["source", "version"]);
  expect(packages.uses).toBe("./.github/workflows/linux-desktop-build.yml");
  expect(packages.with).toEqual({
    ref: "${{ needs.version.outputs.release_sha }}",
    "tauri-config": "src-tauri/tauri.beta.conf.json",
    "artifact-prefix": "linux-packages-${{ needs.version.outputs.tag }}",
    telemetry: true,
    "save-cache": RELEASE_OF_MAIN,
  });
  expect(packages.permissions).toEqual({ contents: "read" });
  const version = { result: "success" };
  expect(evaluateIf(packages.if, { version }, { DURE_RELEASE_LINUX: "true" })).toBe(true);
  for (const value of [undefined, "", "false", "1"])
    expect(evaluateIf(packages.if, { version }, { DURE_RELEASE_LINUX: value })).toBe(false);
  expect(evaluateIf(packages.if, { version: { result: "failure" } }, { DURE_RELEASE_LINUX: "true" })).toBe(false);
  // The macOS jobs never wait for, or depend on, the Linux jobs.
  for (const name of ["source", "candidate", "verification", "host-preflight", "version", "build"]) {
    const needs = [workflow.jobs[name].needs ?? []].flat();
    expect(needs.some((need) => need.startsWith("linux-")), name).toBe(false);
  }
});

test("compiled dependencies come from a cache that only a release of main saves", () => {
  const steps = workflow.jobs.build.steps;
  const cache = steps.find((step) => step.uses?.startsWith(RUST_CACHE));
  expect(cache).toMatchObject({ name: "Restore the compiled dependencies", if: HOSTED_ONLY });
  expect(cache.with).toEqual({
    "prefix-key": "v0-release",
    "shared-key": "macos-app",
    workspaces: "source/hmux -> target\nsource/crates/dure-app -> target\nsource/src-tauri -> target\n",
    "cache-bin": false,
    "save-if": RELEASE_OF_MAIN,
  });
  // Its key covers the Cargo home and every toolchain the build uses, so it
  // comes after all three are set up, and before the build that reads it.
  const index = steps.indexOf(cache);
  for (const setup of ["Isolate Cargo home", "Install the Ghostty VT proof toolchain"])
    expect(index, setup).toBeGreaterThan(steps.findIndex((step) => step.name === setup));
  expect(index).toBeGreaterThan(steps.findIndex((step) => step.uses?.startsWith("dtolnay/rust-toolchain@")));
  expect(index).toBeLessThan(steps.findIndex((step) => step.name === "Build signed and notarized beta"));
  expect(steps.filter((step) => /cache/i.test(step.uses ?? ""))).toEqual([cache]);
  expect(JSON.stringify(cache)).not.toContain("secrets.");
  // The Linux builds keep theirs the same way, under keys of their own.
  expect(linuxWorkflow.on.workflow_call.inputs["save-cache"]).toMatchObject({ default: false, type: "boolean" });
  const sharedKeys = [cache.with["shared-key"]];
  for (const [name, job] of Object.entries(linuxWorkflow.jobs)) {
    const rust = job.steps.filter((step) => step.uses?.startsWith(RUST_CACHE));
    expect(rust, name).toHaveLength(1);
    expect(rust[0].with, name).toMatchObject({
      "prefix-key": "v0-release",
      "cache-bin": false,
      "save-if": "${{ inputs.save-cache && github.ref == 'refs/heads/main' }}",
    });
    sharedKeys.push(rust[0].with["shared-key"]);
  }
  expect(new Set(sharedKeys).size).toBe(sharedKeys.length);
  // No other workflow asks for a copy to be kept, or writes under these keys.
  for (const file of fs.readdirSync(".github/workflows")) {
    if (file === "release.yml" || file === "linux-desktop-build.yml") continue;
    const text = fs.readFileSync(path.join(".github/workflows", file), "utf8");
    expect(text, file).not.toContain("save-cache");
    expect(text, file).not.toContain("v0-release");
  }
});

test("Linux packages build on hosted runners that receive no credentials", () => {
  expect(linuxWorkflow.permissions).toEqual({ contents: "read" });
  expect(Object.keys(linuxWorkflow.on)).toEqual(["workflow_call"]);
  for (const [name, job] of Object.entries(linuxWorkflow.jobs)) {
    expect(JSON.stringify(job["runs-on"]), name).not.toContain("self-hosted");
    expect(JSON.stringify(job), name).not.toMatch(/secrets\.|TAURI_SIGNING|APPLE_/);
    expect(job.environment, name).toBeUndefined();
    for (const step of job.steps) {
      if (step.uses) expect(step.uses).toMatch(/@[0-9a-f]{40}$/);
      if (step.uses?.startsWith("actions/checkout@"))
        expect(step.with["persist-credentials"]).toBe(false);
    }
  }
  expect(linuxWorkflow.jobs.supply["runs-on"]).toBe("macos-15");
  expect(linuxWorkflow.jobs.package.strategy.matrix.include).toEqual([
    { arch: "x86_64", runner: "ubuntu-22.04" },
    { arch: "aarch64", runner: "ubuntu-22.04-arm" },
  ]);
  // Each package starts under a virtual display, runs a terminal command and
  // starts a managed agent, in a release as in a check.
  const smoke = linuxWorkflow.jobs.package.steps.find((step) => step.name === "Start the AppImage under a virtual display");
  expect(smoke.if).toBeUndefined();
  expect(smoke.run).toContain("dbus-run-session -- sh scripts/qa/linux-package-smoke.sh");
  expect(smoke.env).toMatchObject({ DURE_LINUX_SMOKE_TERMINAL: 1, DURE_LINUX_SMOKE_AGENT: 1 });
  expect(smoke.run).toContain("sudo install -m 755 scripts/qa/fake-provider/claude /usr/local/bin/claude");
  // Every package job builds the commit the supply recorded, not a moving ref.
  const checkout = linuxWorkflow.jobs.package.steps.find((step) => step.uses?.startsWith("actions/checkout@"));
  expect(checkout.with.ref).toBe("${{ needs.supply.outputs.sha }}");
});

test("only the protected Linux signing step receives the updater key, and nothing else", () => {
  const job = workflow.jobs["linux-sign"];
  expect(job.needs).toEqual(["source", "version", "linux-packages"]);
  expect(job["runs-on"]).toBe("${{ fromJSON(needs.source.outputs.linux_signing_runner) }}");
  expect(job.environment).toBe("macos-release");
  const signing = job.steps.find((step) => step.name === "Sign the Linux packages");
  expect(signing.env).toEqual({
    TAURI_SIGNING_PRIVATE_KEY: "${{ secrets.TAURI_SIGNING_PRIVATE_KEY }}",
    TAURI_SIGNING_PRIVATE_KEY_PASSWORD: "${{ secrets.TAURI_SIGNING_PRIVATE_KEY_PASSWORD }}",
  });
  expect(signing.run).toBe(
    'node ../scripts/linux-release-packages.mjs sign "$RUNNER_TEMP/linux-packages" "$RUNNER_TEMP/release-linux-assets"',
  );
  // It signs prebuilt packages only: no compiler, bundler or Apple credential.
  expect(JSON.stringify(job)).not.toMatch(/tauri build|cargo |APPLE_|GH_TOKEN|github\.token/);
  const install = job.steps.find((step) => step.name === "Install the pinned Tauri CLI");
  expect(install.run).toBe("corepack pnpm install --frozen-lockfile --ignore-scripts");
  const upload = job.steps.find((step) => step.uses?.startsWith("actions/upload-artifact@"));
  expect(upload.with).toMatchObject({
    name: "release-linux-assets-${{ needs.version.outputs.tag }}",
    "retention-days": 90,
  });
  expect(job.steps.at(-1)).toMatchObject({ if: "always()", "continue-on-error": true });
  const success = { result: "success" };
  expect(evaluateIf(job.if, { source: success, version: success, "linux-packages": success })).toBe(true);
  for (const result of ["failure", "cancelled", "skipped"]) {
    expect(evaluateIf(job.if, { source: success, version: success, "linux-packages": { result } })).toBe(false);
    expect(evaluateIf(job.if, { source: { result }, version: success, "linux-packages": success })).toBe(false);
  }
});

test("linux-sign downloads exactly both packages in parallel, bounded, with one retry", () => {
  const steps = workflow.jobs["linux-sign"].steps;
  const downloads = steps.filter((step) => step.uses?.startsWith("actions/download-artifact@"));
  expect(downloads).toHaveLength(2);
  const [first, retry] = downloads;
  expect(first).toMatchObject({ id: "linux-download", "continue-on-error": true, "timeout-minutes": 10 });
  expect(retry).toMatchObject({ if: "steps.linux-download.outcome == 'failure'", "timeout-minutes": 10 });
  expect(retry["continue-on-error"]).toBeUndefined();
  expect(retry.uses).toBe(first.uses);
  expect(retry.with).toEqual(first.with);
  expect(first.with).toEqual({
    pattern: "linux-packages-${{ needs.version.outputs.tag }}-{x86_64,aarch64}",
    "merge-multiple": true,
    path: "${{ runner.temp }}/linux-packages",
  });
  // The pattern selects exactly the per-architecture package artifacts the
  // called Linux workflow uploads, never its supply or smoke evidence.
  const prefix = workflow.jobs["linux-packages"].with["artifact-prefix"];
  const arches = linuxWorkflow.jobs.package.strategy.matrix.include.map((entry) => entry.arch);
  const uploaded = Object.values(linuxWorkflow.jobs).flatMap((job) =>
    job.steps.filter((step) => step.uses?.startsWith("actions/upload-artifact@")).flatMap((step) =>
      arches.map((arch) => step.with.name.replaceAll("${{ env.ARTIFACT_PREFIX }}", prefix).replaceAll("${{ matrix.arch }}", arch))));
  const tag = (text) => text.replaceAll("${{ needs.version.outputs.tag }}", "v1.2.3");
  expect([...new Set(uploaded.map(tag))].filter((name) => path.matchesGlob(name, tag(first.with.pattern))).sort())
    .toEqual(["linux-packages-v1.2.3-aarch64", "linux-packages-v1.2.3-x86_64"]);
  expect(steps.indexOf(retry)).toBe(steps.indexOf(first) + 1);
  expect(steps.indexOf(retry) + 1).toBe(steps.findIndex((step) => step.name === "Sign the Linux packages"));
  // Both bounded attempts fit inside the job deadline with room to sign and upload.
  expect(workflow.jobs["linux-sign"]["timeout-minutes"]).toBeGreaterThanOrEqual(2 * 10 + 20);
  expect(workflow.jobs["linux-sign"]["timeout-minutes"]).toBeLessThan(120);
});

test("the draft carries Linux only after it was signed, and is unchanged with Linux off", () => {
  const draft = workflow.jobs.draft;
  const ok = { result: "success" }, skipped = { result: "skipped" };
  const macos = { source: ok, version: ok, build: { ...ok, outputs: { entitled: "true" } }, launch: ok };
  expect(evaluateIf(draft.if, { ...macos, "linux-packages": skipped, "linux-sign": skipped })).toBe(true);
  expect(evaluateIf(draft.if, { ...macos, "linux-packages": ok, "linux-sign": ok })).toBe(true);
  for (const [packages, signing] of [["failure", "skipped"], ["success", "failure"], ["success", "skipped"], ["cancelled", "skipped"]])
    expect(evaluateIf(draft.if, { ...macos, "linux-packages": { result: packages }, "linux-sign": { result: signing } })).toBe(false);
  const download = draft.steps.find((step) => step.with?.name === "release-linux-assets-${{ needs.version.outputs.tag }}");
  expect(download.if).toBe("needs.linux-sign.result == 'success'");
  const staging = draft.steps.find((step) => step.name === "Reconcile only missing draft assets");
  expect(staging.env.LINUX_ASSETS).toBe(
    "${{ needs.linux-sign.result == 'success' && format('{0}/release-linux-assets', runner.temp) || '' }}",
  );
  // An empty LINUX_ASSETS passes no fifth argument: the macOS-only stage call.
  const argv = (linuxAssets) => execFileSync(
    "bash",
    ["--noprofile", "--norc", "-c", `set -- ${staging.run.replace(/^node \.\.\/scripts\/release-public\.mjs /, "")}; printf '%s\\n' "$@"`],
    { env: { PATH: "/usr/bin:/bin", TAG: "v1.2.3", RUNNER_TEMP: "/runner temp", RELEASE_SOURCE_SHA: "a".repeat(40), RELEASE_VERIFICATION: "full", LINUX_ASSETS: linuxAssets }, encoding: "utf8" },
  ).trim().split("\n");
  expect(argv("")).toEqual(["stage", "v1.2.3", "/runner temp/release-assets", "a".repeat(40), "full"]);
  expect(argv("/runner temp/release-linux-assets")).toEqual([
    "stage", "v1.2.3", "/runner temp/release-assets", "a".repeat(40), "full", "/runner temp/release-linux-assets",
  ]);
});

test("only the main executable gets the keychain entitlement, and only once the profile secret exists (#1441)", () => {
  const steps = workflow.jobs.build.steps;
  const check = steps.find((step) => step.name === "Check the provisioning profile");
  const build = steps.find((step) => step.name === "Build signed and notarized beta");
  const validate = steps.find((step) => step.id === "assets");
  // The profile, the identity's name and the switch, and nothing that signs.
  expect(check).toMatchObject({
    id: "provisioning",
    env: {
      APPLE_PROVISIONING_PROFILE: "${{ secrets.APPLE_PROVISIONING_PROFILE }}",
      APPLE_SIGNING_IDENTITY: "${{ secrets.APPLE_SIGNING_IDENTITY }}",
      DURE_RELEASE_ENTITLEMENTS: "${{ vars.DURE_RELEASE_ENTITLEMENTS }}",
    },
    run: "node ../scripts/check-macos-provisioning.mjs",
  });
  expect(Object.keys(check.env)).toHaveLength(3);
  expect(workflow.jobs.build.outputs.entitled).toBe("${{ steps.provisioning.outputs.entitled }}");
  // Before the tag nothing reads the profile; only a typo in the switch is
  // refused there, while the version is unused.
  for (const name of ["verification", "host-preflight"]) {
    expect(JSON.stringify(workflow.jobs[name])).not.toContain("PROVISIONING");
    const jobSteps = workflow.jobs[name].steps;
    const typo = jobSteps.find((step) => step.name === "Check the keychain entitlement switch");
    expect(typo, name).toEqual({
      name: "Check the keychain entitlement switch",
      env: { DURE_RELEASE_ENTITLEMENTS: "${{ vars.DURE_RELEASE_ENTITLEMENTS }}" },
      run: "node scripts/check-macos-provisioning.mjs --switch-only",
    });
    expect(jobSteps.indexOf(typo), name).toBeGreaterThan(
      jobSteps.findIndex((step) => step.uses?.startsWith("actions/setup-node@")),
    );
  }

  // Tauri builds in a subshell that keeps no notarization credentials for an
  // entitled app, which the protected build step then entitles, notarizes and
  // packs itself: the updater key and notarization stay in this one step.
  expect(build.env).toMatchObject({
    ENTITLED: "${{ steps.provisioning.outputs.entitled }}",
    ENTITLEMENTS: "${{ steps.provisioning.outputs.entitlements }}",
    PROFILE: "${{ steps.provisioning.outputs.profile }}",
  });
  const notarization = ["APPLE_ID", "APPLE_PASSWORD", "APPLE_TEAM_ID", "APPLE_API_ISSUER", "APPLE_API_KEY", "APPLE_API_KEY_PATH"];
  const tauri = build.run.indexOf("tauri build");
  const subshell = build.run.lastIndexOf("(\n", tauri);
  const withheld = build.run.slice(subshell, tauri);
  expect(withheld).toContain('if [ "$ENTITLED" = true ]; then');
  expect(withheld).toContain(`unset ${notarization.join(" ")}`);
  expect(build.run.indexOf(")\n", tauri)).toBeGreaterThan(tauri);
  const entitle = build.run.indexOf("node ../scripts/entitle-macos-release.mjs src-tauri/target/release/bundle/macos/Dure.app \"$PROFILE\" \"$ENTITLEMENTS\"");
  expect(entitle).toBeGreaterThan(build.run.indexOf(")\n", tauri));
  expect(build.run.slice(build.run.lastIndexOf("if [", entitle), entitle)).toContain('"$ENTITLED" = true');

  // The bundle is held to the profile it was given, or to carrying none.
  expect(validate.env).toMatchObject({
    ENTITLEMENTS: "${{ steps.provisioning.outputs.entitlements }}",
    PROFILE: "${{ steps.provisioning.outputs.profile }}",
  });
  expect(validate.run).toContain('${PROFILE:+--entitlements "$ENTITLEMENTS" --profile "$PROFILE"}');
});

test("the provisioning check runs the release's check alone, by hand, on hosted Macs (#1441)", () => {
  const check = YAML.parse(fs.readFileSync(".github/workflows/macos-provisioning-check.yml", "utf8"));
  expect(Object.keys(check.on)).toEqual(["workflow_dispatch"]);
  expect(check.on.workflow_dispatch).toBeNull();
  expect(check.permissions).toEqual({ contents: "read" });
  const { check: job } = check.jobs;
  // Only hosted Macs, which the keychain script also insists on, and only the
  // protected environment, which only main may use.
  expect(job["runs-on"]).toBe("${{ matrix.os }}");
  expect(job.strategy.matrix.os).toEqual(["macos-15", "macos-26"]);
  expect(job.environment).toBe("macos-release");
  expect(job.if).toBe("github.ref == 'refs/heads/main'");
  expect(job.permissions).toEqual({ contents: "read" });
  const [checkout, node, prepare, run, required, remove, ...rest] = job.steps;
  expect(rest).toEqual([]);
  expect(checkout.uses).toMatch(/^actions\/checkout@[0-9a-f]{40}$/);
  expect(checkout.with).toEqual({ ref: "${{ github.sha }}", "persist-credentials": false });
  expect(node.uses).toMatch(/^actions\/setup-node@[0-9a-f]{40}$/);
  // The certificate reaches the import alone; the check gets the profile, the
  // identity's name and the switch, the same script as the release's step.
  expect(prepare).toEqual({
    name: "Import the signing certificate into a job keychain",
    env: {
      APPLE_CERTIFICATE: "${{ secrets.APPLE_CERTIFICATE }}",
      APPLE_CERTIFICATE_PASSWORD: "${{ secrets.APPLE_CERTIFICATE_PASSWORD }}",
    },
    run: "sh scripts/manage-hosted-signing-keychain.sh prepare",
  });
  const releaseCheck = workflow.jobs.build.steps.find((step) => step.name === "Check the provisioning profile");
  expect(run).toEqual({
    name: releaseCheck.name,
    id: "provisioning",
    env: { ...releaseCheck.env, DURE_RELEASE_ENTITLEMENTS: "on" },
    run: releaseCheck.run.replace("../scripts/", "scripts/"),
  });
  // Without the secret the check passes and signs nothing: the run must not.
  expect(required.env).toEqual({ ENTITLED: "${{ steps.provisioning.outputs.entitled }}" });
  expect(required.if).toBeUndefined();
  for (const [entitled, status] of [["true", 0], ["false", 1], ["", 1]]) {
    const summary = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "dure-provisioning-summary-")), "summary");
    const result = runStep(required.run, { ENTITLED: entitled, GITHUB_STEP_SUMMARY: summary });
    expect(result.status, entitled).toBe(status);
    if (status) expect(result.stdout).toContain("APPLE_PROVISIONING_PROFILE is not set");
    fs.rmSync(path.dirname(summary), { recursive: true, force: true });
  }
  expect(remove).toEqual({
    name: "Remove the job keychain",
    if: "always()",
    "continue-on-error": true,
    run: "sh scripts/manage-hosted-signing-keychain.sh remove",
  });
  expect(JSON.stringify(check).match(/secrets\.\w+/g).sort()).toEqual([
    "secrets.APPLE_CERTIFICATE",
    "secrets.APPLE_CERTIFICATE_PASSWORD",
    "secrets.APPLE_PROVISIONING_PROFILE",
    "secrets.APPLE_SIGNING_IDENTITY",
  ]);
});

test("an entitled build's draft waits for its app to start; an unentitled one only reports (#1441)", () => {
  const launch = workflow.jobs.launch;
  expect(launch).toMatchObject({
    needs: ["version", "build"],
    uses: "./.github/workflows/release-launch-check.yml",
    with: { assets_artifact: "release-assets-${{ needs.version.outputs.tag }}" },
    permissions: { actions: "read", contents: "read" },
  });
  expect(JSON.stringify(launch)).not.toContain("secrets");
  const report = workflow.jobs["launch-report"];
  expect(report.needs).toEqual(["version", "build"]);
  expect(report.permissions).toEqual({ actions: "write", contents: "read" });
  expect(report.steps.map((step) => step.run.split("\n")[0])).toEqual([
    'gh workflow run release-launch-check.yml --repo hebbianai/dure --ref main -f tag="$TAG" -f release_run="$GITHUB_RUN_ID"',
  ]);
  expect(report.steps[0].env).toEqual({ GH_TOKEN: "${{ github.token }}", TAG: "${{ needs.version.outputs.tag }}" });
  // Exactly one of them runs for a built release; nothing waits for the report.
  const runs = (job, entitled, built = "success") =>
    evaluateIf(job.if, { version: { result: "success" }, build: { result: built, outputs: { entitled } } });
  expect([runs(launch, "true"), runs(report, "true")]).toEqual([true, false]);
  expect([runs(launch, "false"), runs(report, "false")]).toEqual([false, true]);
  expect([runs(launch, "true", "failure"), runs(report, "false", "failure")]).toEqual([false, false]);
  for (const job of Object.values(workflow.jobs))
    if (job !== workflow.jobs["queue-wait"]) expect([job.needs ?? []].flat()).not.toContain("launch-report");

  const draft = workflow.jobs.draft;
  const ok = { result: "success" }, skipped = { result: "skipped" };
  const needs = (entitled, launched) => ({
    source: ok, version: ok, build: { ...ok, outputs: { entitled } }, launch: { result: launched },
    "linux-packages": skipped, "linux-sign": skipped,
  });
  for (const launched of ["failure", "cancelled", "skipped"])
    expect(evaluateIf(draft.if, needs("true", launched)), launched).toBe(false);
  expect(evaluateIf(draft.if, needs("true", "success"))).toBe(true);
  expect(evaluateIf(draft.if, needs("false", "skipped"))).toBe(true);
});

test("the launch check counts only on a Mac that stops what no profile vouches for, and fails when a launch fails (#1441)", () => {
  const check = YAML.parse(fs.readFileSync(".github/workflows/release-launch-check.yml", "utf8"));
  expect(Object.keys(check.on).sort()).toEqual(["workflow_call", "workflow_dispatch"]);
  const job = check.jobs.launch;
  expect(job.strategy.matrix.os).toEqual(["macos-15", "macos-26"]);
  expect(job.strategy["fail-fast"]).toBe(false);
  expect(job["continue-on-error"]).toBeUndefined();
  expect(JSON.stringify(check)).not.toContain("secrets.");
  for (const step of job.steps) if (step.uses) expect(step.uses).toMatch(/@[0-9a-f]{40}$/);
  const index = (name) => job.steps.findIndex((step) => step.name === name);
  const enforcement = job.steps[index("Require that this Mac stops an app no profile vouches for")];
  const start = job.steps[index("Start the app from the DMG and as an update")];
  expect(enforcement.run).toMatch(/^node scripts\/require-macos-launch-enforcement\.mjs /);
  expect(index("Require that this Mac stops an app no profile vouches for")).toBeLessThan(
    index("Start the app from the DMG and as an update"),
  );
  // GitHub runs an unset shell as `bash -e`, without pipefail; `shell: bash`
  // is `bash --noprofile --norc -eo pipefail`. Every piped step names it.
  for (const step of job.steps) if (/\|\s*tee\b/.test(step.run ?? "")) expect(step.shell, step.name).toBe("bash");
  const asGitHubRuns = (run, env) =>
    spawnSync("bash", ["--noprofile", "--norc", "-eo", "pipefail", "-c", run], { env: { PATH: "/usr/bin:/bin", ...env } });
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), "dure-launch-step-"));
  try {
    const env = { RUNNER_TEMP: temp, GITHUB_STEP_SUMMARY: path.join(temp, "summary") };
    const failing = "sh -c 'echo the app exited before its window >&2; exit 1'";
    const launched = asGitHubRuns(start.run.replace("sh scripts/qa/macos-release-launch-check.sh", failing), env);
    expect(launched.status).toBe(1);
    expect(fs.readFileSync(path.join(temp, "launch.log"), "utf8")).toContain("the app exited before its window");
    expect(asGitHubRuns(enforcement.run.replace("node scripts/require-macos-launch-enforcement.mjs", failing), env).status).toBe(1);
    // The same text under an unset shell would have passed.
    expect(spawnSync("bash", ["-e", "-c", start.run.replace("sh scripts/qa/macos-release-launch-check.sh", failing)], { env: { PATH: "/usr/bin:/bin", ...env } }).status).toBe(0);
  } finally {
    fs.rmSync(temp, { recursive: true, force: true });
  }
});
