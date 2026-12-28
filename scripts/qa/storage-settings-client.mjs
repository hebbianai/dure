// Settings → Storage in the real app (#1235): worktrees made by real Runs
// (the fake provider stands in for Claude), a second disk nearly full, and
// the page captured in light and dark for each scene the probe shows
// (src/qa/storageSettings.ts).

import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { withoutLocalGitOverrides } from "../lib/git-environment.mjs";
import { captureProbePhases } from "./lib/probe-phase-capture.mjs";
import { fillBuildOutput, HAND_WORKTREES, RUN_WORKTREES, SCENE_PROJECTS } from "./storage-settings-fixture.mjs";

const proof = process.env.DURE_QA_STORAGE_SETTINGS_PROOF;
const evidence = process.env.DURE_QA_EVIDENCE_DIR;
assert.ok(proof && evidence && process.env.DURE_QA_STATE_ROOT, "Run through storage-settings-smoke.sh");
const root = fs.realpathSync(process.env.DURE_QA_STATE_ROOT);
const home = fs.realpathSync(process.env.HOME);
assert.equal(home, path.join(root, "home"), "QA HOME must stay inside its state root");
const { seed, repos } = JSON.parse(fs.readFileSync(path.join(root, "storage-settings-fixture.json"), "utf8"));

const cliPath = fileURLToPath(new URL("../../cli/dure.mjs", import.meta.url));
const environment = { ...process.env };
delete environment.HMUX_SESSION_ID;
delete environment.HMUX_WORKSPACE_ID;
const cli = (...args) => {
  const result = spawnSync(process.execPath, [cliPath, ...args, "--json"], {
    cwd: home, env: environment, encoding: "utf8", timeout: 180_000, maxBuffer: 2 * 1024 * 1024,
  });
  assert.equal(result.status, 0, `dure ${args.join(" ")}: ${result.stderr}\n${result.stdout}`);
  return JSON.parse(result.stdout);
};
const git = (cwd, ...args) => execFileSync("git", [
  "-c", "user.name=Storage QA", "-c", "user.email=qa@example.test", ...args,
], { cwd, env: withoutLocalGitOverrides(), encoding: "utf8", timeout: 20_000 });

// Real Runs make the worktrees, so the checkout authority knows them.
for (const project of new Set(RUN_WORKTREES.map((spec) => spec.project))) {
  cli("projects", "register", `qa-${project}`, "--path", repos[project]);
}
const runs = RUN_WORKTREES.map((spec) => {
  const launched = cli("run", "--project", `qa-${spec.project}`, "--name", spec.name,
    "--worktree", spec.name, "--idempotency-key", `${proof}-${spec.name}`, "ok");
  assert.equal(launched.presentation?.state, "headless", JSON.stringify(launched));
  const agentId = launched.receipt?.plan?.agentId;
  assert.ok(agentId, `${spec.name}: the Run has no Agent`);
  const checkout = launched.receipt.checkoutRegistration?.instance?.canonicalPath
    ?? path.join(repos[spec.project], ".worktrees", spec.name);
  assert.ok(fs.existsSync(checkout), `${spec.name}: no worktree at ${checkout}`);
  return { ...spec, agentId, checkout };
});
for (const run of runs) {
  // A change of its own, so a worktree that is not merged reads "no session".
  fs.writeFileSync(path.join(run.checkout, `${run.name}.md`), `# ${run.name}\n`);
  git(run.checkout, "add", ".");
  git(run.checkout, "commit", "-m", `Work on ${run.name}`);
  if (run.state !== "in_use") {
    const stopped = cli("remove", run.agentId, "--yes");
    assert.equal(stopped.ok, true, `${run.name}: ${JSON.stringify(stopped)}`);
  }
  const repo = repos[run.project];
  if (run.state === "merged") git(repo, "merge", "--no-ff", "--no-edit", git(run.checkout, "branch", "--show-current").trim());
  if (run.state === "dirty") fs.writeFileSync(path.join(run.checkout, "scratch.txt"), "not committed\n");
  if (run.state === "locked") git(repo, "worktree", "lock", run.checkout);
  if (run.state === "contains_checkout") git(run.checkout, "init", "--quiet", path.join(run.checkout, "vendor", "sdk"));
  if (run.state === "ignored_files") {
    fs.writeFileSync(path.join(run.checkout, ".env"), "LOCAL_KEY=1\n");
    fs.mkdirSync(path.join(run.checkout, "output"), { recursive: true });
    fs.writeFileSync(path.join(run.checkout, "output", "shot.png"), "png\n");
    fs.writeFileSync(path.join(run.checkout, "qa.log"), "ok\n");
    fs.writeFileSync(path.join(run.checkout, "trace.log"), "ok\n");
  }
  fillBuildOutput(seed, run.checkout, run.gib);
}
for (const hand of HAND_WORKTREES) {
  const checkout = path.join(repos[hand.project], ".worktrees", hand.name);
  git(repos[hand.project], "worktree", "add", "--quiet", "-b", hand.name, checkout);
  fillBuildOutput(seed, checkout, hand.gib);
}

// A second disk, nearly full: a small sparse image mounted inside the state
// root, out of Finder, and detached when the client ends.
const image = path.join(root, "second-disk.sparseimage");
const mount = path.join(root, "second-disk");
execFileSync("hdiutil", ["create", "-quiet", "-size", "512m", "-type", "SPARSE", "-fs", "APFS",
  "-volname", "QA Second Disk", image.replace(/\.sparseimage$/u, "")], { timeout: 60_000 });
fs.mkdirSync(mount);
execFileSync("hdiutil", ["attach", "-quiet", "-nobrowse", "-noautoopen", "-mountpoint", mount, image], { timeout: 60_000 });
let mounted = true;
function detach() {
  if (!mounted) return;
  for (const force of [[], ["-force"]]) {
    if (spawnSync("hdiutil", ["detach", "-quiet", ...force, mount], { timeout: 60_000 }).status === 0) {
      mounted = false;
      return;
    }
  }
  console.error(`storage-settings: could not detach ${mount}`);
}
process.on("exit", detach);

function diskBytes(directory) {
  const [, line] = execFileSync("df", ["-k", directory], { encoding: "utf8" }).trim().split("\n");
  const [, blocks, , available] = line.trim().split(/\s+/u);
  return { total: Number(blocks) * 1024, free: Number(available) * 1024 };
}

let summary;
try {
  repos.media = path.join(mount, "media");
  fs.mkdirSync(repos.media);
  git(repos.media, "init", "--quiet", "--initial-branch=main");
  fs.writeFileSync(path.join(repos.media, ".gitignore"), "target/\n");
  git(repos.media, "add", ".");
  git(repos.media, "commit", "--quiet", "-m", "Fixture");
  // Real bytes, since a clone cannot cross disks: leave 6% free, below the
  // low-disk line of a tenth.
  const { total, free } = diskBytes(mount);
  const output = path.join(repos.media, "target", "release");
  fs.mkdirSync(output, { recursive: true });
  const chunk = Buffer.alloc(4 * 1024 * 1024, 0x5a);
  const descriptor = fs.openSync(path.join(output, "media.bin"), "wx", 0o600);
  for (let left = free - total * 0.06; left > 0; left -= chunk.length) fs.writeSync(descriptor, chunk);
  fs.closeSync(descriptor);

  fs.writeFileSync(path.join(home, "storage-settings-ready.json"), JSON.stringify({
    scenes: Object.fromEntries(Object.entries(SCENE_PROJECTS).map(
      ([scene, projects]) => [scene, projects.map((project) => repos[project])],
    )),
  }));

  const PHASES = ["light", "dark"].flatMap((theme) => Object.keys(SCENE_PROJECTS).map((scene) => `${scene}-${theme}`));
  const artifacts = process.env.DURE_QA_ARTIFACT_ROOT ?? "artifacts/qa";
  const imageDir = path.join(artifacts, `storage-settings-${proof}`);
  const { reports, images } = await captureProbePhases({
    prefix: "storage-settings", proof, phases: PHASES, home, evidence, imageDir,
  });
  const failures = [];
  for (const phase of PHASES) {
    try {
      verify(phase, reports[phase]);
    } catch (error) {
      failures.push(error.message);
    }
  }
  summary = { result: failures.length === 0 ? "passed" : "failed", failures, images, reports };
  for (const directory of [evidence, imageDir]) {
    fs.writeFileSync(path.join(directory, "storage-settings.json"), JSON.stringify(summary, null, 2));
  }
  assert.deepEqual(failures, [], JSON.stringify(failures));
  console.log("PASS: Settings → Storage lists each worktree once, removable first with what removing frees and why, then the kept ones with their build output and reason and the main checkout; names the action on the button; shows paths only off .worktrees; and gives each disk a free-space bar, in the warning colour only below the low-disk line, in light and dark", { imageDir });
} finally {
  detach();
}

/** What each scene must show, from the fixture: one list per project, each
 * worktree once, removable rows first (largest first, the reason in the
 * primary text colour), then the kept ones and the main checkout. */
function verify(phase, facts) {
  const scene = phase.replace(/-(light|dark)$/u, "");
  const { labels, tokens } = facts;
  assert.equal(facts.dark, phase.endsWith("-dark"), `${phase}: wrong theme`);
  assert.equal(facts.intro, labels.intro, `${phase}: the intro is not the one sentence`);
  assert.deepEqual(facts.projects.map((project) => project.name), SCENE_PROJECTS[scene], `${phase}: wrong projects`);
  const reason = {
    merged: labels.merged, no_session: labels.noSession, in_use: labels.inUse, dirty: labels.dirty,
    locked: labels.locked, contains_checkout: labels.containsCheckout,
    ignored_files: labels.ignoredFiles, hand: labels.notCreated,
  };
  for (const project of facts.projects) {
    const specs = [
      ...RUN_WORKTREES.filter((spec) => spec.project === project.name),
      ...HAND_WORKTREES.filter((spec) => spec.project === project.name).map((spec) => ({ ...spec, state: "hand" })),
    ];
    const byBuildOutput = (left, right) => right.gib - left.gib;
    const removable = specs.filter((spec) => ["merged", "no_session"].includes(spec.state)).sort(byBuildOutput);
    const ignored = specs.filter((spec) => spec.state === "ignored_files");
    const kept = specs.filter((spec) => !removable.includes(spec)).sort(byBuildOutput);
    const rows = project.lists.flat();
    const expected = [...removable, ...kept].map((spec) => [spec.name, reason[spec.state]]);
    const hasMain = rows.at(-1)?.name === labels.mainCheckout;
    assert.deepEqual(
      rows.slice(0, hasMain ? -1 : undefined).map((row) => [row.name.split("/").at(-1), row.status]),
      expected, `${phase}: ${project.name} lists ${JSON.stringify(rows.map((row) => row.name))}`,
    );
    if (project.name !== "notes") {
      assert.ok(hasMain, `${phase}: ${project.name} has no main checkout last`);
      assert.equal(rows.at(-1).path, repos[project.name], `${phase}: ${project.name}'s main checkout path`);
    }
    const rest = rows.length - removable.length;
    assert.equal(project.lists.length, Number(removable.length > 0) + Number(rest > 0), `${phase}: ${project.name}'s lists`);
    assert.equal(project.divider, removable.length > 0 && rest > 0, `${phase}: ${project.name}'s Kept divider`);
    for (const row of rows) {
      assert.ok(row.path === null || !row.path.startsWith(".worktrees/"), `${phase}: ${row.name} shows its default path`);
      assert.equal(row.statusClipped, false, `${phase}: ${row.name}'s status is cut off`);
      const primary = [labels.merged, labels.noSession].includes(row.status);
      assert.equal(row.statusColor, primary ? tokens.foreground : tokens.muted, `${phase}: ${row.name}'s status colour`);
    }
    if (removable.length === 0) {
      assert.equal(project.button, null, `${phase}: ${project.name} offers to remove nothing`);
      assert.ok(project.status.endsWith(labels.none), `${phase}: ${project.name} says ${project.status}`);
    } else {
      assert.match(project.button, new RegExp(`^Remove ${removable.length} · \\S+$`, "u"), `${phase}: ${project.name}'s button`);
      const size = project.button.split(" · ")[1];
      const freed = removable.length === 1 ? `1 removable frees ${size}` : `${removable.length} removable free ${size}`;
      assert.match(project.status, new RegExp(`^Build output \\S+ · ${freed}$`, "u"), `${phase}: ${project.name} says ${project.status}`);
    }
    if (ignored.length === 0) {
      assert.equal(project.ignoredButton, null, `${phase}: ${project.name} unexpectedly offers ignored removal`);
    } else {
      assert.match(
        project.ignoredButton,
        new RegExp(`^Remove ${ignored.length} with ignored files · \\S+$`, "u"),
        `${phase}: ${project.name}'s ignored button`,
      );
    }
  }
  if (scene === "volumes") {
    assert.equal(facts.meters.length, 2, `${phase}: not one bar per disk`);
    const [main, second] = ["app", "media"].map((name) => facts.meters.find((meter) => meter.label.endsWith(`· ${name}`)));
    assert.ok(main && second, `${phase}: the bars do not name their projects`);
    assert.equal(main.fill, tokens.meterFill, `${phase}: a disk with room is not muted`);
    assert.equal(second.fill, tokens.warnFill, `${phase}: the nearly full disk is not in the warning colour`);
    assert.ok(second.value >= 90, `${phase}: the nearly full disk reads ${second.value}% used`);
  } else {
    assert.equal(facts.meters.length, 1, `${phase}: one disk shows ${facts.meters.length} bars`);
    assert.match(facts.meters[0].label, /^\S+ free of \S+$/u);
    assert.equal(facts.meters[0].fill, tokens.meterFill, `${phase}: a disk with room is not muted`);
  }
  if (scene === "many-end") {
    assert.equal(facts.scroll.atEnd, true, `${phase}: not scrolled to the end`);
    assert.equal(facts.projects.at(-1).lists.flat().at(-1).inView, true, `${phase}: the last row is out of view`);
  } else {
    assert.equal(facts.projects[0].headerInView, true, `${phase}: the first project is out of view`);
  }
}
