import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, expect, test } from "vitest";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import {
  checkLinuxSshPrograms,
  stageLinuxDesktop,
  stageLinuxSshPrograms,
  stageSshPrograms,
  supplyLinuxDesktop,
  takeRunSupply,
} from "./linux-desktop-supply.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});
const targets = ["x86_64-unknown-linux-musl", "aarch64-unknown-linux-musl"];

function git(root, ...args) {
  return execFileSync("git", args, { cwd: root, env: withoutLocalGitOverrides(), encoding: "utf8" }).trim();
}

function write(file, body, mode = 0o644) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, body, { mode });
}

function repository() {
  const parent = fs.mkdtempSync(path.join(os.tmpdir(), "dure-linux-supply-"));
  roots.push(parent);
  const root = path.join(parent, "repo");
  write(path.join(root, ".gitignore"), [
    "src-tauri/binaries/",
    "src-tauri/resources/hmux-remote/*/",
    "src-tauri/resources/remote-git-checkout-helper/*/",
    "",
  ].join("\n"));
  write(path.join(root, "hmux/Cargo.toml"), '[workspace.package]\nversion = "0.2.63"\n');
  git(parent, "init", "-q", root);
  git(root, "add", ".");
  git(root, "-c", "user.name=Fixture", "-c", "user.email=fixture@example.test", "-c", "commit.gpgsign=false", "commit", "-qm", "source");
  return { parent, root };
}

const remoteBuildId = (target) => `0.2.63+fixture.dure.${target}.release`;

/**
 * Builds that write labelled bytes where the real scripts write binaries. An
 * SSH tree's binaries hold the id `binaryId` names, as Cargo embeds it.
 */
function supply(root, output, calls = [], host = { platform: "darwin", arch: "arm64" }, { binaryId = remoteBuildId, fail, environment = {} } = {}) {
  return supplyLinuxDesktop({
    root,
    output,
    ...host,
    environment: {
      PATH: process.env.PATH,
      CARGO_BUILD_TARGET: "inherited-target",
      CARGO_BUILD_BUILD_DIR: "inherited-build-directory",
      ...environment,
    },
    execute(command, args, options) {
      const buildDirectory = options.env.CARGO_BUILD_BUILD_DIR;
      const made = Boolean(buildDirectory) && fs.existsSync(buildDirectory);
      calls.push({
        command: [command, ...args].join(" "),
        target: options.env.CARGO_BUILD_TARGET ?? null,
        triples: options.env.HMUX_REMOTE_TRIPLES ?? null,
        ...(options.env.HMUX_BUILD_ID ? { buildId: options.env.HMUX_BUILD_ID } : {}),
        ...(buildDirectory ? { buildDirectory } : {}),
        ...(made ? { holds: fs.readdirSync(buildDirectory).sort() } : {}),
      });
      // Cargo leaves its compiled crates in the build directory.
      if (made) write(path.join(buildDirectory, options.env.CARGO_BUILD_TARGET ?? "remote", "crate"), "compiled");
      if (fail === args[0]) throw new Error("build failed");
      if (args[0] === "scripts/stage-hmux-runtime.sh") {
        for (const name of ["hmux-runtime", "hmux"])
          write(path.join(options.env.HMUX_STAGE_ARTIFACT_DIR, name), `${name} ${options.env.CARGO_BUILD_TARGET}`, 0o755);
      }
      if (args[0] === "scripts/stage-hmux-remote-resources.sh") {
        for (const target of options.env.HMUX_REMOTE_TRIPLES.split(" ")) {
          const tree = path.join(root, "src-tauri/resources/hmux-remote", target);
          for (const name of ["hmux-runtime", "hmux"]) write(path.join(tree, "bin", name), `remote ${name} ${binaryId(target)}`, 0o755);
          write(path.join(tree, "install.json"), `{\n  "buildId": "${remoteBuildId(target)}",\n  "target": "${target}"\n}\n`);
        }
      }
    },
    supplyHelper(repository) {
      const helper = path.join(repository, "src-tauri/resources/remote-git-checkout-helper");
      for (const target of targets) write(path.join(helper, target, "dure-git-checkout-helper"), `helper ${target}`, 0o755);
      write(path.join(helper, "artifact/checkout-helper.json"), '{"schemaVersion":2}\n');
      return helper;
    },
    verifyStatic() {},
  });
}

function stage(root, output, arch = "arm64", calls = []) {
  return stageLinuxDesktop({
    root,
    supply: output,
    platform: "linux",
    arch,
    stageHelper: (repository, directory) => calls.push(["helper", directory]),
    verifyStatic: (_root, target, file) => calls.push(["static", target, fs.readFileSync(file, "utf8")]),
    verifyRuntime: (_root, file) => calls.push(["runtime", path.basename(file)]),
  });
}

test.each([
  ["a Mac with Apple silicon", { platform: "darwin", arch: "arm64" }],
  ["Linux x86_64", { platform: "linux", arch: "x64" }],
])("supply builds every Linux binary on %s and records the source and digests", (_name, host) => {
  const { parent, root } = repository();
  const output = path.join(parent, "supply");
  const calls = [];
  supply(root, output, calls, host);
  // One build directory, new for this supply and never an inherited one.
  const buildDirectory = calls[2].buildDirectory;
  expect(path.dirname(buildDirectory)).toBe(path.join(root, "hmux/target"));
  expect(path.basename(buildDirectory)).toMatch(/^linux-supply-build-/);
  expect(calls).toEqual([
    // Ghostty's proof builder is a host tool: it never sees a cross target,
    // and it builds where the caller's settings say.
    ...targets.map((target) => ({
      command: `node scripts/ensure-ghostty-vt-proof.mjs --target ${target}`,
      target: null,
      triples: null,
      buildDirectory: "inherited-build-directory",
    })),
    // Each later build reuses what the builds before it compiled there.
    { command: "sh scripts/stage-hmux-runtime.sh release", target: targets[0], triples: null, buildDirectory, holds: [] },
    { command: "sh scripts/stage-hmux-runtime.sh release", target: targets[1], triples: null, buildDirectory, holds: [targets[0]] },
    // The SSH host runtimes take a clean release build's own id: the macOS app
    // ships these same bytes, so it sets none of its own.
    { command: "sh scripts/stage-hmux-remote-resources.sh release", target: null, triples: targets.join(" "), buildDirectory, holds: [...targets].sort() },
  ]);
  // The directory goes with the supply; the tree around it stays.
  expect(fs.existsSync(buildDirectory)).toBe(false);
  expect(fs.readdirSync(path.join(root, "hmux/target"))).toEqual([]);
  const receipt = JSON.parse(fs.readFileSync(path.join(output, "receipt.json"), "utf8"));
  expect(receipt.sourceCommit).toBe(git(root, "rev-parse", "HEAD"));
  expect(Object.keys(receipt.files)).toEqual([
    ...targets.flatMap((target) => [`hmux-remote/${target}/bin/hmux`, `hmux-remote/${target}/bin/hmux-runtime`, `hmux-remote/${target}/install.json`]).sort(),
    "remote-git-checkout-helper/aarch64-unknown-linux-musl/dure-git-checkout-helper",
    "remote-git-checkout-helper/artifact/checkout-helper.json",
    "remote-git-checkout-helper/x86_64-unknown-linux-musl/dure-git-checkout-helper",
    ...targets.flatMap((target) => [`sidecars/${target}/hmux`, `sidecars/${target}/hmux-runtime`]).sort(),
  ].sort());
  expect(() => supplyLinuxDesktop({ root, output: path.join(parent, "other"), platform: "linux", arch: "arm64" }))
    .toThrow(/^Only a Mac with Apple silicon or a Linux x86_64 computer builds the Linux desktop supply, and this host is Linux arm64\.\nOn Linux, .*DURE_LINUX_SUPPLY_DIR=/);
  expect(() => supplyLinuxDesktop({ root, output: path.join(parent, "other"), platform: "win32", arch: "x64" }))
    .toThrow(/^Only a Mac with Apple silicon or a Linux x86_64 computer builds the Linux desktop supply, and this host is Windows x86_64\.\n/);
});

test("an SSH tree whose binary lacks its own build id fails the supply", () => {
  const { parent, root } = repository();
  // As if Cargo had reused the sidecar build's crate for the tree's runtime.
  expect(() => supply(root, path.join(parent, "supply"), [], undefined, { binaryId: () => "0.2.63+fixture" }))
    .toThrow(`${path.join(parent, "supply/hmux-remote", targets[0])} hmux-runtime was not built with its build id ${remoteBuildId(targets[0])}`);
});

test("the build directory is made in the Cargo target directory the caller names", () => {
  const { parent, root } = repository();
  const calls = [];
  const targetDirectory = path.join(parent, "cargo-target");
  supply(root, path.join(parent, "supply"), calls, undefined, { environment: { CARGO_TARGET_DIR: targetDirectory } });
  expect(path.dirname(calls[2].buildDirectory)).toBe(targetDirectory);
  expect(fs.readdirSync(targetDirectory)).toEqual([]);
  expect(fs.existsSync(path.join(root, "hmux/target"))).toBe(false);
});

test("a failed build still removes the shared build directory", () => {
  const { parent, root } = repository();
  const calls = [];
  expect(() => supply(root, path.join(parent, "supply"), calls, undefined, { fail: "scripts/stage-hmux-remote-resources.sh" }))
    .toThrow("build failed");
  expect(calls.at(-1).holds).toEqual([...targets].sort());
  expect(fs.existsSync(calls.at(-1).buildDirectory)).toBe(false);
});

test.each([["arm64", "aarch64"], ["x64", "x86_64"]])(
  "stage on Linux %s places the static sidecars under the GNU desktop target and both remote runtimes",
  (arch, machine) => {
    const { parent, root } = repository();
    const output = path.join(parent, "supply");
    supply(root, output);
    // An earlier, different remote tree is replaced, not merged.
    write(path.join(root, "src-tauri/resources/hmux-remote", targets[0], "bin/stale"), "stale");
    const calls = [];
    expect(stage(root, output, arch, calls)).toBe(`${machine}-unknown-linux-gnu`);
    for (const name of ["hmux-runtime", "hmux"]) {
      const file = path.join(root, "src-tauri/binaries", `${name}-${machine}-unknown-linux-gnu`);
      expect(fs.readFileSync(file, "utf8")).toBe(`${name} ${machine}-unknown-linux-musl`);
      expect(fs.statSync(file).mode & 0o777).toBe(0o755);
    }
    expect(fs.readdirSync(path.join(root, "src-tauri/binaries")).sort()).toEqual([
      `hmux-${machine}-unknown-linux-gnu`,
      `hmux-runtime-${machine}-unknown-linux-gnu`,
    ].sort());
    for (const target of targets) {
      const tree = path.join(root, "src-tauri/resources/hmux-remote", target);
      expect(fs.readdirSync(path.join(tree, "bin")).sort()).toEqual(["hmux", "hmux-runtime"]);
      expect(fs.statSync(path.join(tree, "bin/hmux-runtime")).mode & 0o777).toBe(0o755);
      expect(fs.statSync(path.join(tree, "install.json")).mode & 0o777).toBe(0o644);
    }
    expect(calls).toEqual([
      ["static", `${machine}-unknown-linux-musl`, `hmux-runtime ${machine}-unknown-linux-musl`],
      ["static", `${machine}-unknown-linux-musl`, `hmux ${machine}-unknown-linux-musl`],
      ["runtime", `hmux-runtime-${machine}-unknown-linux-gnu`],
      ["helper", path.join(output, "remote-git-checkout-helper")],
    ]);
  },
);

test.each([
  ["a changed file", (output) => fs.appendFileSync(path.join(output, "sidecars/x86_64-unknown-linux-musl/hmux"), "changed"), "digest changed"],
  ["an unlisted file", (output) => write(path.join(output, "sidecars/extra"), "extra"), "differ from its receipt"],
  ["a missing file", (output) => fs.rmSync(path.join(output, "hmux-remote/aarch64-unknown-linux-musl/install.json")), "differ from its receipt"],
  ["another commit", (_output, root) => {
    write(path.join(root, "next"), "next");
    git(root, "add", "next");
    git(root, "-c", "user.name=Fixture", "-c", "user.email=fixture@example.test", "-c", "commit.gpgsign=false", "commit", "-qm", "next");
  }, "built from another commit"],
  ["a dirty checkout", (_output, root) => write(path.join(root, "untracked"), "dirty"), "clean source checkout"],
])("stage refuses %s before staging anything", (_name, change, message) => {
  const { parent, root } = repository();
  const output = path.join(parent, "supply");
  supply(root, output);
  change(output, root);
  expect(() => stage(root, output)).toThrow(message);
  expect(fs.existsSync(path.join(root, "src-tauri/binaries"))).toBe(false);
});

test("stage runs only on Linux x86_64 or arm64", () => {
  const { parent, root } = repository();
  const output = path.join(parent, "supply");
  supply(root, output);
  for (const [platform, arch] of [["darwin", "arm64"], ["linux", "riscv64"]])
    expect(() => stageLinuxDesktop({ root, supply: output, platform, arch })).toThrow("Linux x86_64 or arm64");
});

/** The macOS half: the helper's own staging copies its checked target trees. */
function stageSsh(root, output, calls = []) {
  return stageLinuxSshPrograms({
    root,
    supply: output,
    stageHelper(repository, directory) {
      calls.push(["helper", directory]);
      for (const target of targets) {
        const file = path.join(target, "dure-git-checkout-helper");
        write(path.join(repository, "src-tauri/resources/remote-git-checkout-helper", file), fs.readFileSync(path.join(directory, file)));
      }
    },
  });
}

test("the macOS build stages only the SSH host programs, and both apps' trees check against the receipt", () => {
  const { parent, root } = repository();
  const output = path.join(parent, "supply");
  supply(root, output);
  const calls = [];
  stageSsh(root, output, calls);
  expect(calls).toEqual([["helper", path.join(output, "remote-git-checkout-helper")]]);
  // The Mac app's own sidecars are none of the supply's business.
  expect(fs.existsSync(path.join(root, "src-tauri/binaries"))).toBe(false);
  const resources = path.join(root, "src-tauri/resources");
  expect(checkLinuxSshPrograms(output, resources)).toEqual(
    targets.flatMap((target) => [`hmux-remote/${target}`, `remote-git-checkout-helper/${target}`]),
  );
  // The macOS tree beside them and the helper's receipt are not Linux trees.
  write(path.join(resources, "hmux-remote/aarch64-apple-darwin/bin/hmux"), "macOS");
  write(path.join(resources, "remote-git-checkout-helper/artifact/checkout-helper.json"), "{}");
  expect(() => checkLinuxSshPrograms(output, resources)).not.toThrow();
});

test.each([
  ["a changed byte", (resources) => fs.appendFileSync(path.join(resources, `hmux-remote/${targets[1]}/bin/hmux`), "x"), `hmux-remote/${targets[1]}/bin/hmux differs`],
  ["an extra file", (resources) => write(path.join(resources, `remote-git-checkout-helper/${targets[0]}/extra`), "x"), `remote-git-checkout-helper/${targets[0]} holds other files`],
  ["a missing tree", (resources) => fs.rmSync(path.join(resources, `hmux-remote/${targets[0]}`), { recursive: true }), `hmux-remote/${targets[0]} holds other files`],
  ["a receipt without the tree", (_resources, output) => {
    const file = path.join(output, "receipt.json");
    const receipt = JSON.parse(fs.readFileSync(file, "utf8"));
    for (const name of Object.keys(receipt.files)) if (name.startsWith(`hmux-remote/${targets[1]}/`)) delete receipt.files[name];
    fs.writeFileSync(file, JSON.stringify(receipt));
  }, `lists nothing in hmux-remote/${targets[1]}`],
])("the check refuses %s", (_name, change, message) => {
  const { parent, root } = repository();
  const output = path.join(parent, "supply");
  supply(root, output);
  stageSsh(root, output);
  const resources = path.join(root, "src-tauri/resources");
  change(resources, output);
  expect(() => checkLinuxSshPrograms(output, resources)).toThrow(message);
});

test("an app that downloads the SSH host programs lists the receipt's digests (#4117)", () => {
  const { parent, root } = repository();
  const output = path.join(parent, "supply");
  supply(root, output);
  const { files } = JSON.parse(fs.readFileSync(path.join(output, "receipt.json"), "utf8"));
  const resources = path.join(parent, "resources");
  const list = (target, change = {}) => write(path.join(resources, `hmux-remote/${target}/download.json`), JSON.stringify({
    schemaVersion: 1,
    version: "1.2.3",
    files: {
      hmux: { size: 1, sha256: files[`hmux-remote/${target}/bin/hmux`] },
      "hmux-runtime": { size: 1, sha256: files[`hmux-remote/${target}/bin/hmux-runtime`] },
      "dure-git-checkout-helper": { size: 1, sha256: files[`remote-git-checkout-helper/${target}/dure-git-checkout-helper`] },
      ...change,
    },
  }));
  for (const target of targets) {
    list(target);
    write(path.join(resources, `hmux-remote/${target}/install.json`), fs.readFileSync(path.join(output, `hmux-remote/${target}/install.json`)));
  }
  expect(() => checkLinuxSshPrograms(output, resources)).not.toThrow();
  list(targets[1], { hmux: { size: 1, sha256: "0".repeat(64) } });
  expect(() => checkLinuxSshPrograms(output, resources)).toThrow(`the app lists another hmux-remote/${targets[1]}/bin/hmux`);
});

test("the macOS build refuses a supply that fails its receipt before staging anything", () => {
  const { parent, root } = repository();
  const output = path.join(parent, "supply");
  supply(root, output);
  fs.appendFileSync(path.join(output, `hmux-remote/${targets[0]}/install.json`), "changed");
  const earlier = path.join(root, "src-tauri/resources/hmux-remote", targets[0], "install.json");
  write(earlier, "earlier");
  const calls = [];
  expect(() => stageSsh(root, output, calls)).toThrow("digest changed");
  expect(calls).toEqual([]);
  expect(fs.readFileSync(earlier, "utf8")).toBe("earlier");
});

/**
 * A run whose jobs and artifact lists answer in turn (the last answer repeats;
 * an Error is a failed ask), and a clock the waits move.
 */
function runSupply({ jobs, artifacts = [[]], downloads: failedDownloads = 0, timeoutMs } = {}) {
  const parent = fs.mkdtempSync(path.join(os.tmpdir(), "dure-linux-take-"));
  roots.push(parent);
  let clock = 0;
  const routes = [];
  const downloads = [];
  const logs = [];
  const next = (answers) => {
    const answer = answers.length > 1 ? answers.shift() : answers[0];
    if (answer instanceof Error) throw answer;
    return answer;
  };
  const take = takeRunSupply({
    name: "linux-packages-v1.2.3-supply",
    directory: path.join(parent, "linux-supply"),
    environment: { GITHUB_REPOSITORY: "owner/repo", GITHUB_RUN_ID: "42" },
    api(route) {
      routes.push(route.includes("/artifacts?") ? "artifacts" : "jobs");
      if (route.includes("/artifacts?")) {
        expect(route).toBe("repos/owner/repo/actions/runs/42/artifacts?name=linux-packages-v1.2.3-supply");
        return { artifacts: next(artifacts) };
      }
      expect(route).toBe("repos/owner/repo/actions/runs/42/jobs?filter=latest&per_page=100");
      return { jobs: next(jobs) };
    },
    download(request) {
      downloads.push(path.basename(request.directory));
      expect(request).toMatchObject({ repository: "owner/repo", run: "42", name: "linux-packages-v1.2.3-supply" });
      if (downloads.length <= failedDownloads) throw new Error("gh run download: HTTP 502");
      write(path.join(request.directory, "linux-supply.tar.gz"), "archive");
    },
    unpack: (archive, directory) => write(path.join(directory, "unpacked"), `${path.basename(path.dirname(archive))}: ${fs.readFileSync(archive, "utf8")}`),
    wait: async (milliseconds) => { clock += milliseconds; },
    now: () => clock,
    ...(timeoutMs ? { timeoutMs } : {}),
    log: (line) => logs.push(line),
  });
  return { parent, take, routes, downloads, logs };
}

const supplyJob = (status, conclusion = null) => [{ name: "linux-packages / Hmux for Linux", status, conclusion }];
const kept = [{ name: "linux-packages-v1.2.3-supply", expired: false }];
const unpacked = (parent) => fs.readFileSync(path.join(parent, "linux-supply/unpacked"), "utf8");

test("the build waits for this run's supply job to pass and keep its artifact, then unpacks it into the new directory", async () => {
  const { parent, take, routes, downloads, logs } = runSupply({
    jobs: [supplyJob("queued"), supplyJob("in_progress"), supplyJob("completed", "success")],
    // A job that passed may list its artifact a moment later.
    artifacts: [[], kept],
  });
  expect(await take).toBe(path.join(parent, "linux-supply"));
  // Its artifacts are asked for only once the job has passed.
  expect(routes).toEqual(["jobs", "jobs", "jobs", "artifacts", "jobs", "artifacts"]);
  expect(downloads).toEqual(["linux-supply-archive"]);
  expect(unpacked(parent)).toBe("linux-supply-archive: archive");
  expect(logs).toEqual(["Taking linux-packages-v1.2.3-supply after 180 s"]);
});

test("a re-run that lists no supply job takes the artifact its earlier attempt kept, and an expired copy beside it is left", async () => {
  const { take, routes } = runSupply({ jobs: [[]], artifacts: [[{ ...kept[0], expired: true }, ...kept]] });
  await take;
  expect(routes).toEqual(["jobs", "artifacts"]);
  // Not being listed starts no 5-minute window: only the wait for the supply ends it.
  const unlisted = runSupply({ jobs: [[]], timeoutMs: 60_000 });
  await expect(unlisted.take).rejects.toThrow("linux-packages-v1.2.3-supply did not appear in this run within 1 min");
});

test("failed asks are waited out, up to five in a row, and a failed download is tried once more", async () => {
  const flaky = runSupply({
    jobs: [new Error("HTTP 502"), new Error("timed out"), supplyJob("completed", "success")],
    artifacts: [new Error("HTTP 502"), kept],
    downloads: 1,
  });
  await flaky.take;
  expect(flaky.routes).toEqual(["jobs", "jobs", "jobs", "artifacts", "jobs", "artifacts"]);
  expect(flaky.downloads).toEqual(["linux-supply-archive", "linux-supply-archive-again"]);
  expect(unpacked(flaky.parent)).toBe("linux-supply-archive-again: archive");
  expect(flaky.logs).toEqual([
    "GitHub did not answer about linux-packages-v1.2.3-supply; asking again: HTTP 502",
    "GitHub did not answer about linux-packages-v1.2.3-supply; asking again: timed out",
    "GitHub did not answer about linux-packages-v1.2.3-supply; asking again: HTTP 502",
    "Taking linux-packages-v1.2.3-supply after 180 s",
    "Downloading linux-packages-v1.2.3-supply failed; trying once more: gh run download: HTTP 502",
  ]);
  const down = runSupply({ jobs: [new Error("HTTP 503")] });
  await expect(down.take).rejects.toThrow("GitHub did not answer about linux-packages-v1.2.3-supply 5 times in a row: HTTP 503");
  expect(down.routes).toHaveLength(5);
  // An answer in between starts the count again.
  const failing = Array.from({ length: 4 }, () => new Error("HTTP 502"));
  const recovering = runSupply({
    jobs: [...failing, supplyJob("in_progress"), ...failing, supplyJob("completed", "success")],
    artifacts: [kept],
  });
  await recovering.take;
  expect(recovering.routes).toEqual([...Array(10).fill("jobs"), "artifacts"]);
  // An artifact list that keeps failing names its own error, not a missing artifact.
  const unlisting = runSupply({ jobs: [supplyJob("completed", "success")], artifacts: [new Error("HTTP 403")] });
  await expect(unlisting.take).rejects.toThrow("GitHub did not answer about linux-packages-v1.2.3-supply 5 times in a row: HTTP 403");
  const lost = runSupply({ jobs: [supplyJob("completed", "success")], artifacts: [kept], downloads: 2 });
  await expect(lost.take).rejects.toThrow("gh run download: HTTP 502");
  expect(lost.downloads).toHaveLength(2);
});

test.each([["failure"], ["cancelled"], ["skipped"]])("a supply job that ended %s fails the build at once", async (conclusion) => {
  const { take, routes, downloads } = runSupply({ jobs: [supplyJob("completed", conclusion)] });
  await expect(take).rejects.toThrow(`linux-packages / Hmux for Linux ended ${conclusion} without keeping linux-packages-v1.2.3-supply`);
  expect(routes).toEqual(["jobs"]);
  expect(downloads).toEqual([]);
});

test("a supply that passed without the artifact, kept only an expired one, or never comes fails the build", async () => {
  const unlisted = runSupply({ jobs: [supplyJob("completed", "success")] });
  await expect(unlisted.take).rejects.toThrow("linux-packages / Hmux for Linux passed but this run keeps no linux-packages-v1.2.3-supply");
  expect(unlisted.routes.filter((route) => route === "artifacts")).toHaveLength(6);
  const expired = runSupply({ jobs: [supplyJob("completed", "success")], artifacts: [[{ ...kept[0], expired: true }]] });
  await expect(expired.take).rejects.toThrow(
    "linux-packages-v1.2.3-supply has expired; re-run linux-packages / Hmux for Linux, then Re-run failed jobs",
  );
  const missing = runSupply({ jobs: [supplyJob("in_progress")], timeoutMs: 60_000 });
  await expect(missing.take).rejects.toThrow("linux-packages-v1.2.3-supply did not appear in this run within 1 min");
  expect(missing.routes).toEqual(["jobs", "jobs", "jobs"]);
  expect(missing.downloads).toEqual([]);
});

test("taking the supply needs this run's repository and id", async () => {
  for (const environment of [{}, { GITHUB_REPOSITORY: "owner/repo" }, { GITHUB_REPOSITORY: "owner/repo", GITHUB_RUN_ID: "4 2" }]) {
    await expect(takeRunSupply({ name: "x", directory: "/unused", environment, api: () => { throw new Error("asked"); } }))
      .rejects.toThrow("needs this run's GITHUB_REPOSITORY and GITHUB_RUN_ID");
  }
});

test("the SSH lane builds the Linux programs itself only when no supply artifact is named", async () => {
  const calls = [];
  const lane = (environment) => stageSshPrograms({
    root: "/source",
    environment,
    execute: (command, args, options) => calls.push(["build", [command, ...args].join(" "), options.cwd]),
    take: async (request) => calls.push(["take", request]),
    stage: (request) => calls.push(["stage", request]),
  });
  expect(await lane({ PATH: "/bin" })).toBe("built");
  expect(calls.splice(0)).toEqual([
    ["build", "sh scripts/stage-hmux-remote-resources.sh release", "/source"],
    ["build", "sh scripts/stage-remote-git-checkout-helper.sh", "/source"],
  ]);
  const environment = { DURE_LINUX_SUPPLY_ARTIFACT: "linux-packages-v1.2.3-supply", DURE_LINUX_SUPPLY_DIR: "/runner/temp/linux-supply" };
  expect(await lane(environment)).toBe("taken");
  expect(calls.splice(0)).toEqual([
    ["take", { name: "linux-packages-v1.2.3-supply", directory: "/runner/temp/linux-supply", environment }],
    ["stage", { root: "/source", supply: "/runner/temp/linux-supply" }],
  ]);
  for (const directory of [undefined, "", "linux-supply"])
    await expect(lane({ DURE_LINUX_SUPPLY_ARTIFACT: "x", DURE_LINUX_SUPPLY_DIR: directory })).rejects.toThrow("DURE_LINUX_SUPPLY_DIR must name");
  expect(calls).toEqual([]);
});

test("a supply that cannot be taken fails the lane without a build of its own", async () => {
  const calls = [];
  await expect(stageSshPrograms({
    root: "/source",
    environment: { DURE_LINUX_SUPPLY_ARTIFACT: "x", DURE_LINUX_SUPPLY_DIR: "/runner/temp/linux-supply" },
    execute: (command) => calls.push(command),
    take: async () => { throw new Error("Hmux for Linux ended failure without keeping x"); },
    stage: () => calls.push("stage"),
  })).rejects.toThrow("ended failure");
  expect(calls).toEqual([]);
});

test("the command line checks an app's trees and refuses other arguments", () => {
  const { parent, root } = repository();
  const output = path.join(parent, "supply");
  supply(root, output);
  stageSsh(root, output);
  const cli = (...args) => spawnSync(process.execPath, [path.resolve("scripts/linux-desktop-supply.mjs"), ...args], { encoding: "utf8" });
  const passed = cli("check", output, path.join(root, "src-tauri/resources"));
  expect([passed.status, passed.stderr]).toEqual([0, ""]);
  expect(passed.stdout).toBe(
    `${targets.flatMap((target) => [`hmux-remote/${target}`, `remote-git-checkout-helper/${target}`]).join(", ")} hold the Linux supply's bytes\n`,
  );
  fs.appendFileSync(path.join(root, "src-tauri/resources/hmux-remote", targets[0], "install.json"), " ");
  const changed = cli("check", output, path.join(root, "src-tauri/resources"));
  expect([changed.status, changed.stderr]).toEqual([1, `hmux-remote/${targets[0]}/install.json differs from the Linux supply's receipt\n`]);
  for (const args of [["check", output], ["ssh-programs", output], ["stage"], ["other"]]) {
    const refused = cli(...args);
    expect(refused.status, args.join(" ")).toBe(1);
    expect(refused.stderr).toMatch(/^usage: linux-desktop-supply\.mjs supply .* \| ssh-programs \| check <supply-directory> <resources-directory>\n$/);
  }
});
