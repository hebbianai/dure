import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { expect, test } from "vitest";
import YAML from "yaml";
import {
  isReleaseRunJob,
  RELEASE_RUN_JOBS,
  RETIRED_RELEASE_RUN_JOBS,
} from "./lib/public-release-contract.mjs";
import { SUPPLY_JOB } from "./linux-desktop-supply.mjs";
import { MACOS_BACKEND_JOB, MACOS_HMUX_JOB } from "./macos-release-assembly.mjs";
import { parseForegroundPriorityCommand } from "./run-with-foreground-priority.mjs";

const workflow = YAML.parse(
  fs.readFileSync(".github/workflows/release.yml", "utf8"),
);
// Every job in the signing environment, on the GitHub-hosted runner it uses.
// Linux signing needs no macOS.
const SIGNING_RUNNER_JOBS = {
  verification: "macos-15",
  "host-preflight": "macos-15",
  build: "macos-15",
  "linux-sign": "ubuntu-24.04",
  "linux-manifests": "ubuntu-24.04",
};
const CERTIFICATE_PRESENCE =
  "${{ secrets.APPLE_CERTIFICATE != '' && secrets.APPLE_CERTIFICATE_PASSWORD != '' }}";
const isCertificatePresenceCheck = (step) =>
  step.name === "Require the hosted signing certificate" &&
  step.if === undefined &&
  JSON.stringify(step.env) === JSON.stringify({ CERTIFICATE_CONFIGURED: CERTIFICATE_PRESENCE });
const isCertificateImport = (step) =>
  step.name === "Import the signing certificate into a job keychain";
// Only a release of main's own history, as the source job finds it, hands its
// compiled dependencies on.
const RELEASE_OF_MAIN = "${{ steps.admission.outputs.releaseOfMain == 'true' }}";
const DEPENDENCIES_IN = [
  "Find the compiled dependencies of the last release",
  "Download the compiled dependencies",
  "Unpack the compiled dependencies",
];
const DEPENDENCIES_OUT = [
  "Pack the compiled dependencies for the next release",
  "Keep the compiled dependencies for the next release",
];
// The steps that bring a job the compiled dependencies the last release run
// kept, and keep this one's: `gate` is the condition of the first of each,
// `script` how the job runs release-dependencies.mjs.
function expectDependencySteps(steps, { gate, script, artifact, fallback, allowFallback, workspaces, name }) {
  const named = (step) => steps.find((candidate) => candidate.name === step);
  const [find, download, unpack] = DEPENDENCIES_IN.map(named);
  const [packing, keep] = DEPENDENCIES_OUT.map(named);
  for (const step of [find, download, unpack, packing, keep]) {
    expect(step, name).toBeDefined();
    // Without them, or when one fails, Cargo compiles every crate, as before.
    expect(step["continue-on-error"], `${name}: ${step.name}`).toBe(true);
    expect(step["timeout-minutes"], `${name}: ${step.name}`).toBeLessThanOrEqual(15);
    expect(JSON.stringify(step), `${name}: ${step.name}`).not.toContain("secrets.");
  }
  expect(find).toMatchObject({ id: "dependencies", if: gate, env: { GH_TOKEN: "${{ github.token }}" } });
  const expectedFind = fallback
    ? `node ${script} find ${artifact} ${fallback}`
    : `node ${script} find ${artifact}`;
  expect(`${find.run}`.replace('"$ARTIFACT"', find.env.ARTIFACT)).toBe(expectedFind);
  expect(download).toMatchObject({
    id: "dependencies-download",
    if: "steps.dependencies.outputs.artifact-id != ''",
    with: {
      "artifact-ids": "${{ steps.dependencies.outputs.artifact-id }}",
      "run-id": "${{ steps.dependencies.outputs.run-id }}",
      "github-token": "${{ github.token }}",
      path: "${{ runner.temp }}/release-dependencies-in",
    },
  });
  expect(download.uses).toMatch(/^actions\/download-artifact@[0-9a-f]{40}$/);
  const expectedUnpack = allowFallback
    ? `node ${script} unpack "$RUNNER_TEMP/release-dependencies-in/dependencies.tar" ${workspaces} \${DEPENDENCY_FALLBACK:+--allow ${allowFallback}}`
    : `node ${script} unpack "$RUNNER_TEMP/release-dependencies-in/dependencies.tar" ${workspaces}`;
  expect(unpack).toMatchObject({
    if: "steps.dependencies-download.outcome == 'success'",
    ...(allowFallback ? { env: { DEPENDENCY_FALLBACK: "${{ steps.dependencies.outputs.fallback }}" } } : {}),
  });
  expect(unpack.run.trim()).toBe(expectedUnpack);
  expect(packing).toMatchObject({
    id: "dependencies-pack",
    if: gate,
    run: `node ${script} pack "$RUNNER_TEMP/release-dependencies/dependencies.tar" ${workspaces}`,
  });
  expect(keep).toMatchObject({
    if: "steps.dependencies-pack.outcome == 'success'",
    with: {
      name: artifact,
      path: "${{ runner.temp }}/release-dependencies/dependencies.tar",
      "if-no-files-found": "ignore",
      "retention-days": 14,
      overwrite: true,
    },
  });
  expect(keep.uses).toMatch(/^actions\/upload-artifact@[0-9a-f]{40}$/);
  // In before anything compiles, out last, after the job's own uploads.
  const index = (step) => steps.indexOf(step);
  expect([index(download), index(unpack)], name).toEqual([index(find) + 1, index(find) + 2]);
  expect(index(find), name).toBeGreaterThan(steps.findIndex((step) => step.uses?.startsWith("actions/setup-node@")));
  expect(steps.slice(-2), name).toEqual([packing, keep]);
  // No cache holds Cargo outputs, and nothing cleans the Cargo targets before they are packed.
  for (const step of steps) {
    expect(step.uses ?? "", `${name}: ${step.name}`).not.toMatch(/rust-cache/i);
    if (/cache/i.test(step.uses ?? "")) expect(JSON.stringify(step.with), `${name}: ${step.name}`).not.toMatch(/target/);
    expect(step.run ?? "", `${name}: ${step.name}`).not.toMatch(/\bgit\b[^\n]*\bclean\b|rm -rf[^\n]*target/);
  }
}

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

test.each(["verification", "macos-hmux", "macos-backend", "build"])(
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
          : name === "macos-hmux" || name === "macos-backend"
            ? [`DURE_GHOSTTY_VT_CACHE_ROOT=${runnerTemp}/dure-ghostty-vt`]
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
  // For Beta the short check is the rule, whatever the number (#2865).
  expect(workflow.on.workflow_dispatch.inputs.verification.options).toEqual(["full", "beta"]);
  expect(
    workflow.jobs.source.steps.find((step) => step.id === "admission").run,
  ).toBe('node scripts/release-public.mjs preflight "$RUNNER_TEMP/selection.json"');
  expect(workflow.on.workflow_dispatch.inputs.source_ref).toMatchObject({ default: "main", required: false });
  expect(workflow.on.workflow_dispatch.inputs).not.toHaveProperty("source_sha");
  // The version floor costs a few reads, so a stuck one ends soon (#1598).
  expect(workflow.jobs.source["timeout-minutes"]).toBe(5);
  const selection = workflow.jobs.source.steps.at(-1);
  expect(selection.with).toMatchObject({ name: "release-selection", path: "${{ runner.temp }}/selection.json" });
  expect(selection.with.overwrite).not.toBe(true);
});

test("toolchain installs keep rustup away from the runner user's profiles", () => {
  for (const name of ["verification", "macos-hmux", "macos-backend", "build"]) {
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
  for (const [name, runner] of Object.entries(SIGNING_RUNNER_JOBS)) {
    expect(workflow.jobs[name]["runs-on"], name).toBe(runner);
    expect(workflow.jobs[name].needs).toContain("source");
    expect(workflow.jobs[name].environment).toBe("macos-release");
  }
});

test("every release job runs on a GitHub-hosted runner, and no input picks another", () => {
  // The self-hosted release host was removed after it went unused (last used 2026-11-28).
  expect(workflow.on.workflow_dispatch.inputs).not.toHaveProperty("macos_runner");
  expect(JSON.stringify(workflow)).not.toContain("self-hosted");
  for (const [name, job] of Object.entries(workflow.jobs)) {
    // A called workflow's jobs are checked with that workflow.
    if (job.uses) continue;
    expect(job["runs-on"], name).toMatch(/^(?:ubuntu|macos)-\d+(?:\.\d+)?$/);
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
    expect(refused.stdout).toContain(
      "APPLE_CERTIFICATE and APPLE_CERTIFICATE_PASSWORD must be configured in the macos-release environment",
    );
  }
  expect(workflow.jobs.version.needs).toEqual(
    expect.arrayContaining(["verification", "host-preflight"]),
  );
});

test("the build imports the certificate from the protected helper, and removes it after the DMG", () => {
  const steps = workflow.jobs.build.steps;
  const imports = steps.filter(isCertificateImport);
  expect(imports).toHaveLength(1);
  const [certificate] = imports;
  expect(certificate.if).toBeUndefined();
  expect(certificate).toMatchObject({
    env: {
      APPLE_CERTIFICATE: "${{ secrets.APPLE_CERTIFICATE }}",
      APPLE_CERTIFICATE_PASSWORD: "${{ secrets.APPLE_CERTIFICATE_PASSWORD }}",
    },
    run: "sh ../scripts/manage-hosted-signing-keychain.sh prepare",
  });
  const index = (name) => steps.findIndex((step) => step.name === name);
  // Dependency install scripts, sidecar staging, and third-party Rust
  // compilation run before the identity exists. Between the import and the
  // signing/bundling step runs only the protected provisioning check, which
  // signs a throwaway probe with the identity (#1441).
  expect(index("Stage macOS Hmux sidecars")).toBeGreaterThan(index("Install pinned dependencies"));
  expect(index("Compile frontend and desktop app")).toBeGreaterThan(index("Stage macOS Hmux sidecars"));
  expect(steps.indexOf(certificate)).toBeGreaterThan(index("Compile frontend and desktop app"));
  expect(steps.indexOf(certificate)).toBe(index("Check the provisioning profile") - 1);
  expect(index("Check the provisioning profile")).toBe(index("Build signed and notarized beta") - 1);
  const removal = steps[index("Remove the job keychain")];
  expect(removal).toMatchObject({
    if: "always()",
    "continue-on-error": true,
    run: "sh ../scripts/manage-hosted-signing-keychain.sh remove",
  });
  expect(steps.indexOf(removal)).toBeGreaterThan(index("Package the signed app into a DMG"));
  expect(steps.indexOf(removal)).toBeLessThan(steps.findIndex((step) => step.id === "assets"));
  for (const name of ["verification", "macos-hmux"]) {
    const toolchain = workflow.jobs[name].steps.find(
      (step) => step.name === "Install the Ghostty VT proof toolchain",
    );
    expect(toolchain, name).toMatchObject({
      run: "rustup toolchain install 1.85.0 --profile minimal",
    });
    expect(toolchain.if, name).toBeUndefined();
  }
  expect(
    workflow.jobs["macos-backend"].steps.find(
      (step) => step.name === "Install the Ghostty VT proof toolchain",
    ),
  ).toMatchObject({
    if: "vars.DURE_RELEASE_LINUX != 'true'",
    run: "rustup toolchain install 1.85.0 --profile minimal",
  });
  for (const name of ["verification", "build"]) {
    // Tauri's build scripts and the push gates call a bare `pnpm`.
    const jobSteps = workflow.jobs[name].steps;
    const corepack = jobSteps.find((step) => step.name === "Enable the pinned package manager");
    expect(corepack.if, name).toBeUndefined();
    expect(corepack, name).toMatchObject({
      // The build has the workflow's own commit beside the release's source.
      run: name === "build"
        ? "node ../scripts/ci-prepare-pnpm.mjs"
        : "node scripts/ci-prepare-pnpm.mjs || corepack enable",
    });
    expect(jobSteps.indexOf(corepack), name).toBeLessThan(
      jobSteps.findIndex((step) =>
        step.name === "Compile frontend and desktop app" || step.run === "corepack pnpm verify:release",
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
    "needs.verification.result == 'skipped' && inputs.verification == 'beta'",
  );
  expect(
    workflow.jobs.version.steps.find((step) => step.id === "version").run,
  ).toContain("release-public.mjs version");
  expect(workflow.jobs.version.steps.at(-1).run).toContain(
    "public-repository.yml --repo hebbianai/dure --ref",
  );
});

test("a Beta release approves signing and checks the Mac before any version ref exists", () => {
  const preflight = workflow.jobs["host-preflight"];
  expect(preflight.if).toBe("inputs.verification == 'beta'");
  expect(preflight.needs).toEqual(["source", "candidate"]);
  expect(preflight["runs-on"]).toEqual(workflow.jobs.build["runs-on"]);
  expect(preflight.environment).toBe(workflow.jobs.build.environment);
  const runs = preflight.steps.map((step) => step.run ?? "");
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
  expect(admitted("beta", "skipped", "success")).toBe(true);
  for (const result of ["failure", "cancelled", "skipped"])
    expect(admitted("beta", "skipped", result)).toBe(false);
  // The short check's former name no longer admits a version.
  expect(admitted("emergency-0.2", "skipped", "success")).toBe(false);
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

test("only the protected build step receives signing credentials", () => {
  const compile = workflow.jobs.build.steps.find(
    (step) => step.name === "Compile frontend and desktop app",
  );
  expect(compile.run).toContain(
    'node scripts/run-with-build-storage.mjs full -- corepack pnpm tauri build --config src-tauri/tauri.beta.conf.json "$@" --no-bundle',
  );
  expect(compile.run).toContain(
    'set --\npackage=src-tauri/tauri.macos-package.conf.json\nif [ -f "$package" ]; then set -- --config "$package"; fi\n',
  );
  const build = workflow.jobs.build.steps.find(
    (step) => step.name === "Build signed and notarized beta",
  );
  expect(build.run).toContain("node ../scripts/check-macos-signing.mjs");
  expect(build.run).toContain(
    "node scripts/run-with-build-storage.mjs full -- corepack pnpm tauri bundle --config src-tauri/tauri.beta.conf.json \"$@\" --bundles app",
  );
  expect(build.run).toContain(
    'set --\npackage=src-tauri/tauri.macos-package.conf.json\nif [ -f "$package" ]; then set -- --config "$package"; fi\n'.replace(/^(?=.)/gm, "  "),
  );
  expect(fs.existsSync("src-tauri/tauri.macos-package.conf.json")).toBe(true);
  // The bundler never packages the DMG here: see the dedicated step below.
  expect(build.run).not.toMatch(/--bundles\s+\S*dmg/);
  expect(build.env).not.toHaveProperty("TAURI_BUNDLER_DMG_IGNORE_CI");
  expect(build.env).not.toHaveProperty("APPLE_CERTIFICATE");
  expect(build.env).not.toHaveProperty("APPLE_CERTIFICATE_PASSWORD");
  const linuxSigning = [
    workflow.jobs["linux-sign"].steps.find((step) => step.name === "Sign the Linux packages"),
    workflow.jobs["linux-manifests"].steps.find((step) => step.name === "Sign the Linux install manifests"),
  ];
  // The step that publishes the version refs gets the tag deploy key and no
  // other secret (#1598).
  const tagPush = workflow.jobs.version.steps.find((step) => step.id === "version");
  expect(JSON.stringify(tagPush).match(/secrets\.\w+/g)).toEqual(["secrets.RELEASE_TAG_KEY"]);
  for (const [name, job] of Object.entries(workflow.jobs)) {
    for (const step of job.steps ?? []) {
      // Before the tag a job may learn only whether the certificate exists.
      if (name !== "build" && !linuxSigning.includes(step) && step !== tagPush && !isCertificatePresenceCheck(step))
        expect(JSON.stringify(step)).not.toContain("secrets.");
      if (!isCertificateImport(step))
        expect(JSON.stringify(step)).not.toMatch(/secrets\.APPLE_CERTIFICATE(?:_PASSWORD)? }}/);
      if (step !== build && !linuxSigning.includes(step))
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
  const compile = workflow.jobs.build.steps.find(
    (step) => step.name === "Compile frontend and desktop app",
  );
  const compileLines = compile.run
    .split("\n")
    .filter((line) => /node \.\.\/scripts\/run-with-foreground-priority\.mjs/.test(line));
  expect(compileLines).toHaveLength(2);
  const parseCompileLine = (line) => {
    const argv = execFileSync(
      "bash",
      [
        "--noprofile",
        "--norc",
        "-c",
        `RUNNER_TEMP=/runner-temp; set -- --config package.json; set -- ${line.trim().replace(/^node \S+ /, "")}; printf '%s\\n' "$@"`,
      ],
      { env: { PATH: "/usr/bin:/bin" }, encoding: "utf8" },
    ).trim().split("\n");
    return parseForegroundPriorityCommand(argv);
  };
  expect(parseCompileLine(compileLines[0])).toEqual({
    label: "release app build",
    command: "node",
    args: [
      "scripts/run-with-build-storage.mjs", "full", "--",
      "node", "../scripts/assemble-macos-shared-app.mjs", "build-library",
      "--config", "src-tauri/tauri.beta.conf.json", "--config", "package.json",
      "/runner-temp/macos-shared/libdure_app.dylib",
    ],
  });
  expect(parseCompileLine(compileLines[1])).toEqual({
    label: "release app build",
    command: "node",
    args: [
      "scripts/run-with-build-storage.mjs", "full", "--",
      "corepack", "pnpm", "tauri", "build", "--config", "src-tauri/tauri.beta.conf.json", "--config", "package.json", "--no-bundle", "--no-sign",
    ],
  });

  const build = workflow.jobs.build.steps.find(
    (step) => step.name === "Build signed and notarized beta",
  );
  const lines = build.run.split("\n").filter((line) => /tauri (?:build|bundle)/.test(line));
  expect(lines).toHaveLength(1);
  // The guard comes from protected main, like every orchestration helper.
  expect(lines[0].trim()).toMatch(/^node \.\.\/scripts\/run-with-foreground-priority\.mjs /);
  const argv = execFileSync(
    "bash",
    ["--noprofile", "--norc", "-c", `set -- --config package.json; set -- ${lines[0].trim().replace(/^node \S+ /, "")}; printf '%s\\n' "$@"`],
    { env: { PATH: "/usr/bin:/bin" }, encoding: "utf8" },
  ).trim().split("\n");
  expect(parseForegroundPriorityCommand(argv)).toEqual({
    label: "release build",
    command: "node",
    args: [
      "scripts/run-with-build-storage.mjs", "full", "--",
      "corepack", "pnpm", "tauri", "bundle", "--config", "src-tauri/tauri.beta.conf.json", "--config", "package.json", "--bundles", "app",
    ],
  });
});

test.each(["macos-hmux", "macos-backend", "build", "draft"])(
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
  // Runs from before a job's removal still list it, and their drafts stay recoverable.
  for (const name of RETIRED_RELEASE_RUN_JOBS) {
    expect(workflow.jobs, name).not.toHaveProperty(name);
    expect(isReleaseRunJob(name), name).toBe(true);
  }
});

test("the workflow stops at immutable draft staging and never changes the client feed", () => {
  expect(workflow.jobs.draft.needs).toEqual([
    "source",
    "version",
    "macos-hmux",
    "macos-backend",
    "build",
    "launch",
    "linux-packages",
    "linux-sign",
  ]);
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
  for (const name of ["candidate", "version", "macos-hmux", "macos-backend", "build", "linux-manifests", "linux-sign", "draft"]) {
    const [control, source] = checks(name);
    expect(control.with.ref).toBe("${{ github.sha }}");
    expect(control.with.path).toBeUndefined();
    expect(source.with.path).toBe("source");
    expect(source.with.ref).toBe(["candidate", "version"].includes(name)
      ? "${{ needs.source.outputs.source_sha }}" : "${{ needs.version.outputs.release_sha }}");
    expect(workflow.jobs[name].defaults.run["working-directory"]).toBe("source");
    for (const step of workflow.jobs[name].steps) {
      if (/node .*\/(?:assemble-macos-shared-app|release-public|prepare-release-candidate|validate-release-assets|build-latest-json|bundle-release-dmg|linux-release-packages|macos-release-assembly|verify-release-state|run-with-foreground-priority)\.mjs/.test(step.run ?? ""))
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
  // Only the read-only check of the app's Linux SSH host programs comes between.
  expect(steps.slice(build + 1, dmg).map((step) => step.name)).toEqual([
    "Check the app's Linux SSH host programs against the Linux supply",
  ]);
  expect(steps.findIndex((step) => step.id === "assets")).toBeGreaterThan(dmg + 1);
  expect(steps[dmg].env).toEqual({ APPLE_SIGNING_IDENTITY: "${{ secrets.APPLE_SIGNING_IDENTITY }}" });
  expect(steps[dmg].run).toBe(
    'node ../scripts/bundle-release-dmg.mjs --config src-tauri/tauri.beta.conf.json --sign --log-dir "$RUNNER_TEMP/dure-dmg-logs"',
  );
  expect(steps[dmg].if).toBeUndefined();
  // The packager never rebuilds, re-signs or re-notarizes the app, so it gets
  // neither the bundler nor the updater key nor notarization credentials.
  expect(JSON.stringify(steps[dmg])).not.toMatch(/tauri (?:build|bundle)|TAURI_SIGNING|APPLE_ID|APPLE_PASSWORD|APPLE_API/);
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
    "published-host-tools": true,
    "signed-manifests": "${{ needs.version.outputs.linux_manifests == 'true' }}",
    "release-dependencies": "${{ needs.source.outputs.release_of_main == 'true' }}",
  });
  expect(packages.permissions).toEqual({ contents: "read", actions: "read" });
  const version = { result: "success" };
  expect(evaluateIf(packages.if, { version }, { DURE_RELEASE_LINUX: "true" })).toBe(true);
  for (const value of [undefined, "", "false", "1"])
    expect(evaluateIf(packages.if, { version }, { DURE_RELEASE_LINUX: value })).toBe(false);
  expect(evaluateIf(packages.if, { version: { result: "failure" } }, { DURE_RELEASE_LINUX: "true" })).toBe(false);
  // No macOS job waits for a Linux job through `needs`; with Linux packages on,
  // build's assembly takes the Linux supply itself (below).
  for (const name of ["source", "candidate", "verification", "host-preflight", "version", "macos-hmux", "macos-backend", "build"]) {
    const needs = [workflow.jobs[name].needs ?? []].flat();
    expect(needs.some((need) => need.startsWith("linux-")), name).toBe(false);
  }
});

test("parallel macOS workspace jobs run alongside build without signing secrets (#5257)", () => {
  const hmux = workflow.jobs["macos-hmux"];
  const backend = workflow.jobs["macos-backend"];
  const build = workflow.jobs.build;

  // All three start immediately after `version`; `build` does not wait in `needs`.
  for (const [name, job] of [["macos-hmux", hmux], ["macos-backend", backend], ["build", build]]) {
    expect(job.needs, name).toEqual(["source", "version"]);
    expect(job["runs-on"], name).toBe("macos-15");
    expect(job.steps[0]["working-directory"], name).toBe("${{ github.workspace }}");
  }
  expect("macos-hmux").toMatch(MACOS_HMUX_JOB);
  expect("macos-backend").toMatch(MACOS_BACKEND_JOB);

  // Neither helper workspace job enters the signing environment or sees any secret.
  for (const [name, job] of [["macos-hmux", hmux], ["macos-backend", backend]]) {
    expect(job.environment, name).toBeUndefined();
    expect(JSON.stringify(job), name).not.toMatch(/secrets\.|TAURI_SIGNING|APPLE_/);
    expect(job.permissions, name).toEqual({ contents: "read", actions: "read" });
  }

  const hmuxUpload = hmux.steps.find((step) => step.with?.name === "macos-hmux-${{ needs.version.outputs.tag }}");
  const backendUpload = backend.steps.find((step) => step.with?.name === "macos-backend-${{ needs.version.outputs.tag }}");
  expect(hmuxUpload?.with).toMatchObject({ path: "${{ runner.temp }}/macos-hmux.tar.gz", overwrite: true });
  expect(backendUpload?.with).toMatchObject({ path: "${{ runner.temp }}/macos-backend.tar.gz", overwrite: true });

  // `build` stages unsigned Hmux sidecars first, compiles dist/ and `dure`
  // ONCE before importing signing secrets (with the real backend runtime
  // fingerprint), and then stages/signs backend artifacts and runs `tauri
  // bundle` with zero Cargo invocation inside the protected step.
  const stageSidecars = build.steps.find((step) => step.name === "Stage macOS Hmux sidecars");
  expect(stageSidecars).toBeDefined();
  expect(JSON.stringify(stageSidecars)).not.toContain("secrets.");
  expect(stageSidecars.env).toEqual({
    DURE_MACOS_HMUX_ARTIFACT: "macos-hmux-${{ needs.version.outputs.tag }}",
    DURE_MACOS_ASSEMBLY_DIR: "${{ runner.temp }}/macos-assembly",
    GH_TOKEN: "${{ github.token }}",
  });
  expect(stageSidecars.run).toContain("node ../scripts/macos-release-assembly.mjs stage-hmux-sidecars");

  const compile = build.steps.find((step) => step.name === "Compile frontend and desktop app");
  expect(compile).toBeDefined();
  expect(compile.env).toEqual({
    DURE_TELEMETRY_KEY: "${{ vars.DURE_TELEMETRY_KEY }}",
    DURE_DICTATION_HELPER: "released",
  });
  expect(JSON.stringify(compile)).not.toMatch(/secrets\.|GH_TOKEN|github\.token/);
  expect(compile.run).toContain("node scripts/stage-mobile-runtime.mjs");
  expect(compile.run).toContain("corepack pnpm typecheck");
  expect(compile.run).toContain("corepack pnpm build:frontend");
  expect(compile.run).toContain("export APPLE_SIGNING_IDENTITY='Developer ID Application: release'");
  expect(compile.run).toContain("node ../scripts/assemble-macos-shared-app.mjs is-shared-source");
  expect(compile.run).toContain("node ../scripts/assemble-macos-shared-app.mjs extract-starter");
  expect(compile.run).toContain("node ../scripts/assemble-macos-shared-app.mjs build-library");
  expect(compile.run).toContain("--no-bundle --no-sign");
  expect(compile.run).toContain('"beforeBuildCommand":""');
  expect(compile.run).not.toContain('"bundle":{"active":false');

  const signedBuild = build.steps.find((step) => step.name === "Build signed and notarized beta");
  expect(signedBuild.env).toMatchObject({
    DURE_MACOS_HMUX_ARTIFACT: "macos-hmux-${{ needs.version.outputs.tag }}",
    DURE_MACOS_BACKEND_ARTIFACT: "macos-backend-${{ needs.version.outputs.tag }}",
    DURE_MACOS_ASSEMBLY_DIR: "${{ runner.temp }}/macos-assembly",
    GH_TOKEN: "${{ github.token }}",
  });
  const stageIndex = signedBuild.run.indexOf("node ../scripts/macos-release-assembly.mjs stage");
  const unsetTokenIndex = signedBuild.run.indexOf("unset GH_TOKEN");
  const tauriBundleIndex = signedBuild.run.indexOf("corepack pnpm tauri bundle");
  expect(stageIndex).toBeGreaterThan(-1);
  expect(unsetTokenIndex).toBeGreaterThan(stageIndex);
  expect(tauriBundleIndex).toBeGreaterThan(unsetTokenIndex);
  expect(signedBuild.run).not.toContain("pnpm build:frontend");
  expect(signedBuild.run).not.toContain("tauri build");
  expect(signedBuild.run).not.toContain("beforeBuildCommand");
});

test("a release with Linux packages ships one build of the Linux SSH host programs in both apps", () => {
  const linuxOn = "vars.DURE_RELEASE_LINUX == 'true'";
  const prefix = workflow.jobs["linux-packages"].with["artifact-prefix"];
  expect(prefix).toBe("linux-packages-${{ needs.version.outputs.tag }}");
  expect(linuxWorkflow.env.ARTIFACT_PREFIX).toMatch(/^\$\{\{ inputs\.artifact-prefix \|\| /);
  const upload = linuxWorkflow.jobs.supply.steps.find((step) => step.with?.name === "${{ env.ARTIFACT_PREFIX }}-supply");
  expect(upload.with.path).toBe("${{ runner.temp }}/linux-supply.tar.gz");
  // The macOS build names that artifact when this run builds the Linux
  // packages, and always carries its read-only token to take macos-hmux,
  // macos-backend, and optional linux-supply from this run.
  const build = workflow.jobs.build;
  const step = build.steps.find((entry) => entry.name === "Build signed and notarized beta");
  expect(step.env).toMatchObject({
    DURE_LINUX_SUPPLY_ARTIFACT: `\${{ ${linuxOn} && format('${prefix.replace("${{ needs.version.outputs.tag }}", "{0}")}-supply', needs.version.outputs.tag) || '' }}`,
    DURE_LINUX_SUPPLY_DIR: "${{ runner.temp }}/linux-supply",
    GH_TOKEN: "${{ github.token }}",
  });
  expect(build.permissions).toEqual({ contents: "read", actions: "read" });
  expect(JSON.parse(fs.readFileSync("package.json", "utf8")).scripts["remote-tools:stage:release"]).toBe(
    "node scripts/stage-macos-remote-tools.mjs release && node scripts/linux-desktop-supply.mjs ssh-programs && node scripts/host-tools.mjs pack-for-release",
  );
  // Each app proves it holds the receipt's bytes after it is built and
  // before anything ships it.
  const index = (steps, name) => steps.findIndex((entry) => entry.name === name);
  // A source from before the take built them itself, and has nothing to check.
  const predates = [
    "if ! grep -Fq 'linux-desktop-supply.mjs ssh-programs' package.json; then",
    '  echo "This source predates one build of the SSH host programs for both apps; nothing to check."',
    "  exit 0",
    "fi",
  ];
  // The guard's string is the lane a source with the take runs.
  const lane = predates[0].match(/grep -Fq '([^']+)' package\.json/)[1];
  expect(JSON.parse(fs.readFileSync("package.json", "utf8")).scripts["remote-tools:stage:release"]).toContain(lane);
  const macCheck = build.steps[index(build.steps, "Check the app's Linux SSH host programs against the Linux supply")];
  expect(macCheck.if).toBe(linuxOn);
  expect(macCheck.run.trim().split("\n")).toEqual([
    ...predates,
    'node ../scripts/linux-desktop-supply.mjs check "$RUNNER_TEMP/linux-supply" src-tauri/target/release/bundle/macos/Dure.app/Contents/Resources/resources',
  ]);
  expect(index(build.steps, macCheck.name)).toBeGreaterThan(index(build.steps, step.name));
  expect(index(build.steps, macCheck.name)).toBeLessThan(index(build.steps, "Package the signed app into a DMG"));
  // Each Linux job checks what both of its finished packages ship.
  const linuxSteps = linuxWorkflow.jobs.package.steps;
  const linuxCheck = linuxSteps[index(linuxSteps, "Check the packages' Linux SSH host programs against the supply")];
  expect(linuxCheck.run.trim().split("\n")).toEqual([
    ...predates,
    'trees="$RUNNER_TEMP/packaged-ssh-programs"',
    'mkdir "$trees" "$trees/deb" "$trees/appimage"',
    'dpkg-deb -x src-tauri/target/release/bundle/deb/*.deb "$trees/deb"',
    'image=$(ls "$PWD"/src-tauri/target/release/bundle/appimage/*.AppImage)',
    '(cd "$trees/appimage" && "$image" --appimage-extract >/dev/null)',
    'for resources in "$trees"/deb/usr/lib/*/resources "$trees"/appimage/squashfs-root/usr/lib/*/resources; do',
    '  node scripts/linux-desktop-supply.mjs check "$RUNNER_TEMP/linux-supply" "$resources"',
    "done",
  ]);
  expect(index(linuxSteps, linuxCheck.name)).toBeGreaterThan(index(linuxSteps, "Finish the AppImage and Debian packages"));
  expect(index(linuxSteps, linuxCheck.name)).toBeLessThan(index(linuxSteps, "Collect the packages"));
  // The build finds the supply job by its name, and keeps its artifact past an
  // approval's wait.
  expect(linuxWorkflow.jobs.supply.name).toMatch(SUPPLY_JOB);
  expect(`linux-packages / ${linuxWorkflow.jobs.supply.name}`).toMatch(SUPPLY_JOB);
  expect(upload.with["retention-days"]).toBeGreaterThanOrEqual(14);
});

test("compiled dependencies pass from one release run of main to the next, never through a cache", () => {
  expect(workflow.jobs.source.outputs.release_of_main).toBe(RELEASE_OF_MAIN);
  for (const [name, artifact, workspaces, allowFallback, compileStep, uploadName] of [
    [
      "macos-hmux",
      "release-dependencies-macos-hmux",
      "hmux",
      "crates/dure-app src-tauri",
      "Build macOS Hmux sidecars and SSH host runtime",
      "macos-hmux-${{ needs.version.outputs.tag }}",
    ],
    [
      "macos-backend",
      "release-dependencies-macos-backend",
      "crates/dure-app",
      "hmux src-tauri",
      "Build macOS backend and dictation helper",
      "macos-backend-${{ needs.version.outputs.tag }}",
    ],
    [
      "build",
      "release-dependencies-macos-app",
      "src-tauri",
      "hmux crates/dure-app",
      "Compile frontend and desktop app",
      "release-assets-${{ needs.version.outputs.tag }}",
    ],
  ]) {
    const job = workflow.jobs[name];
    expect(job.permissions, name).toEqual({ contents: "read", actions: "read" });
    expectDependencySteps(job.steps, {
      name,
      gate: "needs.source.outputs.release_of_main == 'true'",
      script: "../scripts/release-dependencies.mjs",
      artifact,
      fallback: "release-dependencies-macos",
      allowFallback,
      workspaces,
    });
    const index = (stepName) => job.steps.findIndex((step) => step.name === stepName);
    expect(index(DEPENDENCIES_IN[0]), name).toBeGreaterThan(index("Isolate Cargo home"));
    if (name === "macos-hmux") {
      expect(index(DEPENDENCIES_IN[0]), name).toBeGreaterThan(index("Install the Ghostty VT proof toolchain"));
    }
    expect(index(DEPENDENCIES_IN[2]), name).toBeLessThan(index(compileStep));
    expect(index(DEPENDENCIES_OUT[0]), name).toBeGreaterThan(
      job.steps.findIndex((step) => step.with?.name === uploadName),
    );
  }
  // The Linux builds of a release do the same, each under a name of its own;
  // the nightly and pull request builds don't.
  expect(linuxWorkflow.on.workflow_call.inputs["release-dependencies"]).toMatchObject({ default: false, type: "boolean" });
  for (const [name, artifact, workspaces] of [
    ["supply", "release-dependencies-linux-supply", "hmux crates/dure-app"],
    ["package", "release-dependencies-linux-package-${{ matrix.arch }}", "crates/dure-app src-tauri"],
  ]) {
    const job = linuxWorkflow.jobs[name];
    expect(job.permissions, name).toEqual({ contents: "read", actions: "read" });
    expectDependencySteps(job.steps, {
      name,
      gate: "inputs.release-dependencies",
      script: "scripts/release-dependencies.mjs",
      artifact,
      workspaces,
    });
  }
  const nightly = YAML.parse(fs.readFileSync(".github/workflows/linux-desktop.yml", "utf8"));
  expect(nightly.jobs.packages.with ?? {}).not.toHaveProperty("release-dependencies");
  // No other workflow reads or keeps them.
  for (const file of fs.readdirSync(".github/workflows")) {
    if (file === "release.yml" || file === "linux-desktop-build.yml") continue;
    const text = fs.readFileSync(path.join(".github/workflows", file), "utf8");
    expect(text, file).not.toMatch(/release-dependencies/);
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
  // The supply needs no Mac (the proof script pins the bytes both build), and
  // runs on a GitHub-hosted runner, never the queue's own (#2866).
  expect(linuxWorkflow.jobs.supply["runs-on"]).toBe("ubuntu-24.04");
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

test("every release build of the app has the history and tags that What's new is read from (#5714)", () => {
  const forRelease = "${{ inputs.published-host-tools && '0' || '1' }}";
  const windows = YAML.parse(fs.readFileSync(".github/workflows/windows-desktop-build.yml", "utf8"));
  const windowsRelease = YAML.parse(fs.readFileSync(".github/workflows/windows-release.yml", "utf8"));
  const source = (job) => job.steps.find((step) => step.uses?.startsWith("actions/checkout@") && !/github\.sha/.test(step.with.ref));
  expect(source(workflow.jobs.build).with["fetch-depth"]).toBe(0);
  expect(source(workflow.jobs.draft).with["fetch-depth"]).toBe(0);
  expect(source(linuxWorkflow.jobs.package).with["fetch-depth"]).toBe(forRelease);
  expect(source(windows.jobs.build).with["fetch-depth"]).toBe(forRelease);
  expect(workflow.jobs["linux-packages"].with["published-host-tools"]).toBe(true);
  expect(windowsRelease.jobs.installer.with["published-host-tools"]).toBe(true);
});

test("only the protected manifest signer takes the key while the desktop compiles", () => {
  const job = workflow.jobs["linux-manifests"];
  expect(job.needs).toEqual(["source", "version"]);
  expect(job.permissions).toEqual({ contents: "read", actions: "read" });
  expect(job.strategy).toEqual({ "fail-fast": false, matrix: { arch: ["x86_64", "aarch64"] } });
  for (const arch of job.strategy.matrix.arch) expect(isReleaseRunJob(`linux-manifests (${arch})`)).toBe(true);
  expect(isReleaseRunJob("linux-manifests (other)")).toBe(false);
  expect(job.if).toContain("needs.version.outputs.linux_manifests == 'true'");
  const signer = job.steps.find((step) => step.name === "Sign the Linux install manifests");
  expect(signer.env).toEqual({
    TAURI_SIGNING_PRIVATE_KEY: "${{ secrets.TAURI_SIGNING_PRIVATE_KEY }}",
    TAURI_SIGNING_PRIVATE_KEY_PASSWORD: "${{ secrets.TAURI_SIGNING_PRIVATE_KEY_PASSWORD }}",
  });
  expect(signer.run).toBe('node ../scripts/linux-release-packages.mjs manifest "$RUNNER_TEMP" "$RUNNER_TEMP/signatures" "${{ matrix.arch }}"');
  expect(job.steps.at(-1).with).toMatchObject({
    name: "linux-packages-${{ needs.version.outputs.tag }}-signature-${{ matrix.arch }}", path: "${{ runner.temp }}/signatures",
  });
  const steps = linuxWorkflow.jobs.package.steps;
  const upload = steps.findIndex((step) => step.with?.name === "${{ env.ARTIFACT_PREFIX }}-backend-${{ matrix.arch }}-${{ github.run_attempt }}");
  const build = steps.findIndex((step) => step.name === "Build the AppImage and Debian packages");
  const finish = steps.findIndex((step) => step.name === "Finish the AppImage and Debian packages");
  expect(steps[upload].if).toBe("inputs.signed-manifests");
  expect(steps[upload - 1].run).toContain("beforeBuildCommand");
  expect(upload).toBeLessThan(build);
  expect(steps[build].run).toContain('"beforeBuildCommand":""');
  expect(steps[finish - 1].run).toContain("linux-manifest-artifacts.mjs");
  expect(steps[finish - 1].if).toBe("inputs.signed-manifests");
});

test("only the protected Linux signing step receives the updater key, and nothing else", () => {
  const job = workflow.jobs["linux-sign"];
  expect(job.needs).toEqual(["source", "version", "linux-packages"]);
  expect(job["runs-on"]).toBe("ubuntu-24.04");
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
  expect(JSON.stringify(job)).not.toMatch(/tauri (?:build|bundle)|cargo |APPLE_|GH_TOKEN|github\.token/);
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
  // What is downloaded is checked, and those bytes are signed next.
  const check = steps.findIndex((step) => step.name === "Check the AppImages' lists of the SSH host programs");
  expect(steps.indexOf(retry) + 1).toBe(check);
  expect(steps[check]["continue-on-error"]).toBeUndefined();
  expect(steps[check].run).toContain('node ../scripts/linux-release-packages.mjs check "$RUNNER_TEMP/linux-packages"');
  expect(steps[check].run).toContain('node ../scripts/host-tools.mjs check-appimages "$RUNNER_TEMP/linux-packages"');
  expect(check + 1).toBe(steps.findIndex((step) => step.name === "Sign the Linux packages"));
  // Both bounded attempts fit inside the job deadline with room to sign and upload.
  expect(workflow.jobs["linux-sign"]["timeout-minutes"]).toBeGreaterThanOrEqual(2 * 10 + 20);
  expect(workflow.jobs["linux-sign"]["timeout-minutes"]).toBeLessThan(120);
});

test("the draft carries Linux only after it was signed, and is unchanged with Linux off", () => {
  const draft = workflow.jobs.draft;
  const ok = { result: "success" }, skipped = { result: "skipped" };
  const macos = {
    source: ok,
    version: ok,
    "macos-hmux": ok,
    "macos-backend": ok,
    build: { ...ok, outputs: { entitled: "true" } },
    launch: ok,
  };
  expect(evaluateIf(draft.if, { ...macos, "linux-packages": skipped, "linux-sign": skipped })).toBe(true);
  expect(evaluateIf(draft.if, { ...macos, "linux-packages": ok, "linux-sign": ok })).toBe(true);
  for (const job of ["macos-hmux", "macos-backend"]) {
    for (const result of ["failure", "cancelled", "skipped"]) {
      expect(
        evaluateIf(draft.if, { ...macos, [job]: { result }, "linux-packages": skipped, "linux-sign": skipped }),
        `${job}=${result}`,
      ).toBe(false);
    }
  }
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
  const tauri = build.run.indexOf("tauri bundle");
  expect(tauri).toBeGreaterThan(-1);
  const subshell = build.run.lastIndexOf("(\n", tauri);
  const withheld = build.run.slice(subshell, tauri);
  expect(withheld).toContain('if [ "$ENTITLED" = true ] || [ -f "$shared_library" ]; then');
  expect(withheld).toContain(`unset ${notarization.join(" ")}`);
  expect(build.run.indexOf(")\n", tauri)).toBeGreaterThan(tauri);
  const finalize = build.run.indexOf('node ../scripts/assemble-macos-shared-app.mjs finalize "$@"');
  expect(finalize).toBeGreaterThan(build.run.indexOf(")\n", tauri));
  expect(build.run.slice(build.run.lastIndexOf("if [", finalize), finalize)).toContain('"$ENTITLED" = true');
  const entitle = build.run.indexOf('node ../scripts/entitle-macos-release.mjs src-tauri/target/release/bundle/macos/Dure.app "$PROFILE" "$ENTITLEMENTS"');
  expect(entitle).toBeGreaterThan(finalize);
  expect(build.run.slice(build.run.lastIndexOf("elif [", entitle), entitle)).toContain('"$ENTITLED" = true');
  const telemetry = steps.find((step) => step.name === "Verify compiled telemetry configuration");
  expect(telemetry.run).toContain("compiledTelemetryBinary('src-tauri/target/release/bundle/macos/Dure.app')");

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
    source: ok, version: ok, "macos-hmux": ok, "macos-backend": ok,
    build: { ...ok, outputs: { entitled } }, launch: { result: launched },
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

// A debug build of the backend reads DURE_TEST_REPLACEMENT_WAIT_MS, and keeps
// its debug assertions. What builds a program outside the tests therefore builds
// it with --release, but for these, whose programs never ship.
const DEVELOPMENT_BUILDS = [
  // The debug backend that a QA run asks for by commit.
  ".github/workflows/control-plane-macos-artifact.yml",
  // The phone library that CI links for iOS and throws away (#4211).
  "package.json mobile-rust:ios",
  // The app on the maintainer's own iPhone.
  "scripts/ios-device-dev.mjs",
  // A helper that development scripts on Windows build for themselves.
  "scripts/lib/windows-process-job.mjs",
];

// What in `text`, a script, a workflow or a Tauri config, would build a program
// without --release or keep debug assertions in one.
function developmentBuilds(text) {
  const lines = text
    .replace(/^\s*(?:#|\/\/).*$/gm, "")
    .replace(/\s*\\\r?\n\s*/g, " ")
    // `cargo test` and its like only run what they build.
    .replace(/\bcargo (?:\+\S+ )?(?:test|clippy|check|run) (?:(?!&&|[;|\n]).)*/g, "");
  const commands = [
    ...lines.matchAll(/\bcargo (?:\+\S+ )?(?:build|install|rustc|zigbuild)(?: (?=[-$])|\s*$)(?:(?!&&|[;|\n]).)*/gm),
    ...lines.matchAll(/["']cargo["'],\s*\[?\s*["'](?:build|install|rustc|zigbuild)["'][^\]]*/g),
  ].map(([command]) => command);
  // Two staging scripts take the profile as an argument, "release" for what ships.
  const chosen = /^\s*release\)\s*hmux_cargo_profile_args=--release\b/m.test(text) ? "$hmux_cargo_profile_args" : "--release";
  return [
    ...commands.filter((command) => !command.includes("--release") && !command.includes(chosen)),
    ...[...lines.matchAll(/--profile(?:["',\s=]+)(?:dev|test)\b|debug[-_]assertions|--debug\b/gi)].map(([found]) => found),
  ];
}

test("nothing that builds what ships builds it for development (#3787)", () => {
  const tracked = execFileSync("git", ["ls-files", "-z", "--", ".github", "scripts", "src-tauri/*.json", "*Dockerfile", "*Cargo.toml", "*.cargo/config.toml"], {
    encoding: "utf8",
  }).split("\0").filter(Boolean);
  const read = (file) => fs.readFileSync(file, "utf8");
  const scripts = JSON.parse(read("package.json")).scripts;
  const sources = [
    ...tracked
      .filter((file) => /^\.github\/.*\.ya?ml$|^scripts\/.*\.(?:mjs|sh|ps1|py)$|^src-tauri\/tauri[^/]*\.json$|(?:^|\/)(?:Dockerfile|\.cargo\/config\.toml)$/.test(file))
      // The tests, and the checks of a program that is already built.
      .filter((file) => !/\.test\.mjs$|^scripts\/qa\//.test(file))
      .map((file) => [file, read(file)]),
    ...Object.entries(scripts)
      .filter(([name]) => !name.split(":").includes("test"))
      .map(([name, command]) => [`package.json ${name}`, command]),
  ];
  // The builds of the backend, Hmux and the relay that ship, and the workflow of a release.
  for (const file of ["scripts/install-dure-cli.mjs", "scripts/stage-hmux-runtime.sh", "crates/dure-relay/Dockerfile", ".github/workflows/release.yml"])
    expect(sources.map(([name]) => name)).toContain(file);

  const found = sources.filter(([, text]) => developmentBuilds(text).length > 0).map(([name]) => name);
  expect(found.sort()).toEqual([...DEVELOPMENT_BUILDS].sort());
  // What the packages are made with stages no debug program either.
  for (const [name, command] of Object.entries(scripts))
    if (/(?:^|:)build(?::|$)|:stage:release$/.test(name)) expect(command, name).not.toMatch(/:stage:dev\b|\bdebug\b/);
  // Without its argument this script builds for development.
  expect(scripts["hmux:runtime:stage:release"]).toBe("sh scripts/stage-hmux-runtime.sh release");
  // No manifest turns debug assertions on, for one package either.
  const manifests = tracked.filter((file) => /(?:^|\/)(?:Cargo|config)\.toml$/.test(file));
  expect(manifests).toEqual(expect.arrayContaining(["crates/dure-app/Cargo.toml", ".cargo/config.toml"]));
  expect(manifests.filter((file) => /^[^#\n]*debug[-_]assertions\s*=\s*true/m.test(read(file)))).toEqual([]);

  // Each way to write one is found, and a release build is not.
  for (const text of [
    "cargo build --locked -p dure-control-plane",
    "cargo build \\\n  --locked",
    "cd hmux\ncargo build\n",
    '"cargo", [\n"build",\n// "--release",\n]',
    "cargo build --release --profile dev",
    '"cargo",\n[\n"build",\n"--locked",\n]',
    '["--profile", "dev"]',
    "tauri build --debug",
    "CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS: true",
    "RUSTFLAGS='-C debug-assertions'",
    "cargo build --locked $hmux_cargo_profile_args",
  ])
    expect(developmentBuilds(text), text).not.toEqual([]);
  for (const text of ["cargo build \\\n  --locked --release", '"cargo", ["build", "--release"]', "tauri build --bundles app", "cargo test --profile dev", "# cargo build --locked"])
    expect(developmentBuilds(text), text).toEqual([]);
});
