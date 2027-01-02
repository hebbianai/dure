import { readFileSync } from "node:fs";
import { describe, expect, it, vi } from "vitest";
import { parseOpts } from "../cli/lib/cli-options.mjs";
import { runDestination } from "../cli/lib/agent-run.mjs";
import { cloudRunProblem } from "../cli/lib/agent-start-query.mjs";
import { CHOOSE_PLACE, CLOUD_CHOICE } from "../cli/lib/contracts/start-place.mjs";
import { chooseRunPlace, placeForRun, placeLine, placeSaysAccount, worktreeBase } from "../cli/lib/run-place.mjs";

// What the backend really answers: kept_place_tests.rs holds it to this file.
const KEPT = JSON.parse(readFileSync(new URL("../crates/dure-app/control-plane/src/workflow_tests/kept_places.json", import.meta.url), "utf8"));
const NOW = 1_800_000_000_000;
const DAY = 24 * 60 * 60 * 1000;
const work = { kind: "credential_reference", reference_id: "work", credential_generation: "generation-2" };
const backendWith = (capabilities = [CHOOSE_PLACE], transport = { kind: "local" }) =>
  ({ profile: { id: "local", transport, expected: { capabilities } } });

async function choose(flags, destination, { providerId = "codex", backend = backendWith(), parentClaim = { agentId: "lead" } } = {}) {
  const opts = parseOpts(["--project", "dure", "--cloud-if-possible", ...flags, "Do it"], { run: true });
  const requestBackend = vi.fn(async (_profile, { operation }) => ({ result: operation === "agent_spawn.choose_place"
    ? { schemaVersion: 1, destination } : { schemaVersion: 1, projects: [] } }));
  const choice = await chooseRunPlace(opts, { backend, requestBackend, providerId, executionProfile: work, idempotencyKey: "key-1", parentClaim });
  const asked = requestBackend.mock.calls.map(([, request]) => request).filter(({ operation }) => operation === "agent_spawn.choose_place");
  return { opts, choice, asked };
}

const line = (choice, accountNotice, profile = choice.executionProfile, worktree) =>
  placeLine(choice, { receipt: { plan: { request: { executionProfile: profile, worktree } } }, accountNotice }, NOW);
const here = (why) => ({ kind: "here", why });

describe("dure run --cloud-if-possible", () => {
  it("starts in the cloud with the environment the backend names, and says so with the account", async () => {
    const { opts, choice, asked } = await choose([], { kind: "cloud", environmentId: "org~asenvcfg_qa", leftPercent: 82, resetsAtMs: NOW + 2 * DAY });
    expect(opts).toMatchObject({ cloud: true, environmentId: "org~asenvcfg_qa" });
    expect(asked).toHaveLength(1);
    expect(asked[0].body).toEqual({ schemaVersion: 1, idempotencyKey: "key-1", providerId: "codex", executionProfile: work,
      accountFixed: false, parentClaim: { agentId: "lead" }, place: { kind: "project", projectId: "dure" } });
    expect(line(choice)).toBe("Dure chose Codex Cloud, account “work”: 82% left this week, resets in 2 days.");
  });

  it("leaves out a caller on another computer, which the backend can't look up", async () => {
    const { asked } = await choose([], { kind: "cloud" }, { parentClaim: { clientId: "client-1", agentId: "lead" } });
    expect(asked[0].body).not.toHaveProperty("parentClaim");
  });

  it("keeps the default environment and leaves out a week nobody knows", async () => {
    const { opts, choice } = await choose([], { kind: "cloud" });
    expect(opts.environmentId).toBe("default");
    expect(line(choice)).toBe("Dure chose Codex Cloud, account “work”.");
  });

  it("names the account the start took, with that account's own week", async () => {
    const { opts, choice } = await choose([], { kind: "cloud", leftPercent: 82 }, { providerId: "claude" });
    expect(opts).toMatchObject({ cloud: true });
    expect(opts.environmentId).toBeUndefined();
    const home = { ...work, reference_id: "home" };
    expect(line(choice, { reason: "first", leftPercent: 43, resetsAtMs: NOW + 5 * 60 * 60 * 1000 }, home))
      .toBe("Dure chose Claude's cloud, account “home”: 43% left this week, resets in 5 hours.");
    expect(line(choice, { reason: "planned" }, home)).toBe("Dure chose Claude's cloud, account “home”.");
  });

  it.each([
    [{ reason: "cloud_task_private", kind: "home_path", line: 12 }, "line 12 has a home folder path."],
    [{ reason: "unpublished", files: 3, commits: 0 }, "3 changed files aren't pushed, so the cloud wouldn't see them."],
    [{ reason: "unpublished", files: 0, commits: 1 }, "1 commit isn't pushed, so the cloud wouldn't see it."],
    [{ reason: "unpublished", files: 1, commits: 2 }, "1 changed file and 2 commits aren't pushed, so the cloud wouldn't see them."],
    [{ reason: "branch", name: "main", ahead: 2, behind: 0 }, "the cloud starts from main, which doesn't have 2 commits of this checkout."],
    [{ reason: "branch", name: "main", ahead: 1, behind: 3 },
      "the cloud starts from main, which doesn't have 1 commit of this checkout and has 3 commits that this checkout doesn't have."],
    [{ reason: "default_branch" }, "Git doesn't know which branch the cloud starts from. For the next time, run git remote set-head origin --auto."],
    [{ reason: "setup", code: "cloud_cli_old" }, "Codex CLI on the backend's computer is too old for Codex Cloud. Update it to 0.179.0 or later."],
    [{ reason: "setup", code: "cloud_newer" }, "Codex Cloud isn't set up for this project yet.\nThe check ended with cloud_newer."],
    [{ reason: "room" }, "no Codex account that can run this project in the cloud has room."],
    [{ reason: "account", id: "home" }, "account “home” ran this project in the cloud before, but Dure can't choose it by itself. To use it there: dure run --cloud --account home"],
    [{ reason: "unused" }, "Codex Cloud isn't set up for this project and account yet, as far as Dure knows."],
    [{ reason: "setup", code: "cloud_sign_in" }, "Codex Cloud isn't set up for this project yet.\nCodex Cloud couldn't start this task: Codex needs a ChatGPT sign-in"],
  ])("runs here and says why: %j", async (why, words) => {
    const { opts, choice } = await choose([], here(why));
    expect(opts.cloud).toBeUndefined();
    expect(line(choice)).toContain(`Dure chose this computer: ${words}`);
  });

  it("says what the cloud doesn't get of the folder it was asked from", async () => {
    const said = async (unsent) => line((await choose([], { ...KEPT.cloudFromFolder.destination, unsent })).choice, undefined, { kind: "provider_default" });
    expect(await said(KEPT.cloudFromFolder.destination.unsent)).toBe("Dure chose Codex Cloud. It doesn't get 1 changed file and 1 commit from your folder.");
    expect(await said({ files: 0, commits: 2 })).toBe("Dure chose Codex Cloud. It doesn't get 2 commits from your folder.");
    for (const unsent of [undefined, null, { files: 0, commits: 0 }, { files: "many" }]) {
      expect(await said(unsent)).toBe("Dure chose Codex Cloud.");
    }
  });

  it("names the preview branch and warns about changed files only outside the project folder", async () => {
    const worktree = { kind: "dedicated", branch: "agent/fix-login-1a2b3c4d" };
    const branch = " It works in its own worktree, branch agent/fix-login-1a2b3c4d.";
    const commits = await choose([], here({ reason: "unpublished", files: 0, commits: 2 }));
    expect(line(commits.choice, undefined, work, worktree)).toBe(
      "Dure chose this computer: 2 commits aren't pushed, so the cloud wouldn't see them." + branch);
    const changed = await choose([], here({ reason: "unpublished", files: 1, commits: 2 }));
    const why = "Dure chose this computer: 1 changed file and 2 commits aren't pushed, so the cloud wouldn't see them.";
    expect(line(changed.choice, undefined, work, worktree)).toBe(
      why + branch + " It doesn't have your changed files. To work with them, use --here.");
    expect(line(changed.choice, undefined, work, { kind: "project_root" })).toBe(why);
  });

  it("keeps the branch beside the reason when setup instructions follow on another line", async () => {
    const { choice } = await choose([], here({ reason: "setup", code: "cloud_sign_in" }));
    expect(line(choice, undefined, work, { kind: "dedicated", branch: "agent/fix" }).split("\n")[0]).toBe(
      "Dure chose this computer: Codex Cloud isn't set up for this project yet. It works in its own worktree, branch agent/fix.");
  });

  it.each([undefined, "reviewer"])("uses --worktree here and leaves the cloud branch to Dure with name %s", async (name) => {
    const flags = ["--worktree", "fix", ...(name ? ["--name", name] : [])];
    for (const destination of [here({ reason: "room" }), { kind: "cloud", environmentId: "asenvcfg_qa" }]) {
      const { opts, choice, asked } = await choose(flags, destination);
      expect(asked).toHaveLength(1);
      expect(runDestination(opts, { placeChoice: choice })).toEqual({
        agentName: name ?? "fix", suppliedName: name ?? "fix",
        worktree: destination.kind === "cloud" ? destination : { kind: "dedicated", branch: "agent/fix" },
      });
    }
  });

  it("says a repeated start and a reason it doesn't know without inventing one", async () => {
    for (const reason of ["planned", "something_newer"]) {
      expect(line((await choose([], here({ reason }))).choice)).toBe("Dure chose this computer, as when this Run was first sent.");
    }
  });

  it("doesn't ask the backend when an option or the provider needs this computer, or the backend can't answer", async () => {
    const options = await choose(["--worktree", "fix", "--model", "opus"], undefined);
    expect(options.asked).toEqual([]);
    expect(line(options.choice)).toBe("Dure chose this computer: the cloud can't do what --model asks for.");
    const pinned = await choose(["--worktree", "fix", "--branch", "topic/fix", "--base-commit", "a".repeat(40)], undefined);
    expect(pinned.asked).toEqual([]);
    expect(runDestination(pinned.opts, { placeChoice: pinned.choice }).worktree).toEqual({
      kind: "dedicated", branch: "topic/fix", base_commit_sha: "a".repeat(40),
    });
    const lead = await choose(["--lead"], undefined);
    expect(line(lead.choice)).toContain("--lead asks for");
    const provider = await choose([], undefined, { providerId: "opencode" });
    expect(line(provider.choice)).toContain("can't start opencode agents in the cloud");
    const old = await choose([], undefined, { backend: backendWith([]) });
    expect(line(old.choice)).toContain("Update the backend.");
    for (const { opts, asked } of [options, lead, provider, old]) {
      expect(asked).toEqual([]);
      expect(opts.cloud).toBeUndefined();
    }
  });

  it("starts on the account the backend found when the selected one can't run the task there", async () => {
    const home = { ...work, reference_id: "home" };
    const { choice } = await choose([], { kind: "cloud", executionProfile: home, leftPercent: 60 }, { providerId: "claude" });
    expect(choice.executionProfile).toEqual(home);
    expect(line(choice)).toBe("Dure chose Claude's cloud, account “home”: 60% left this week.");
  });

  it("runs here when the check fails", async () => {
    const opts = parseOpts(["--project", "dure", "--cloud-if-possible", "Do it"], { run: true });
    const requestBackend = vi.fn(async (_profile, { operation }) => {
      if (operation === "agent_spawn.choose_place") throw new Error("timeout");
      return { result: { schemaVersion: 1, projects: [] } };
    });
    const choice = await chooseRunPlace(opts, { backend: backendWith(), requestBackend, providerId: "codex",
      executionProfile: work, idempotencyKey: "key-1" });
    expect(opts.cloud).toBeUndefined();
    expect(choice.executionProfile).toEqual(work);
    expect(line(choice)).toBe("Dure chose this computer: Dure couldn't check whether the cloud can run it.");
  });

  it("leaves the account to its own line where the place line doesn't name it", () => {
    for (const [kind, reason, said] of [["cloud", "planned", true], ["cloud", "first", true], ["cloud", "limit", false],
      ["here", "first", true], ["here", "planned", false], ["here", "limit", false]]) {
      expect(placeSaysAccount({ destination: { kind } }, { reason })).toBe(said);
    }
  });

  it("names a server, and keeps a named account", async () => {
    const { choice, asked } = await choose(["--account", "work"], here({ reason: "room" }),
      { backend: backendWith([CHOOSE_PLACE], { kind: "ssh", host: "server" }) });
    expect(asked[0].body.accountFixed).toBe(true);
    expect(line(choice)).toMatch(/^Dure chose server: /);
  });

  it("refuses to mix with the options of --cloud", () => {
    const problem = (...flags) => cloudRunProblem("codex", parseOpts(["--cloud-if-possible", ...flags], { run: true }));
    expect(problem()).toBeUndefined();
    expect(problem("--worktree", "fix")).toBeUndefined();
    expect(problem("--cloud")).toContain("not both");
    for (const flags of [["--env", "a"], ["--push"], ["--no-push"], ["--list-environments"]]) {
      expect(problem(...flags)).toContain("require --cloud");
    }
  });
});

describe("dure run without a place, for a repository whose person chose the cloud when possible", () => {
  const set = { kind: "cloud", setFor: "owner/name" };
  async function run(flags = [], { providerId = "codex", capabilities = [CHOOSE_PLACE, CLOUD_CHOICE], destination = set, answer } = {}) {
    const opts = parseOpts(["--project", "dure", ...flags, "Do it"], { run: true });
    const bodies = [];
    const requestBackend = async (_profile, { operation, body }) => {
      if (operation !== "agent_spawn.choose_place") return { result: { schemaVersion: 1, projects: [] } };
      bodies.push(body);
      return answer ? answer() : { result: { schemaVersion: 1, destination } };
    };
    const choice = await placeForRun(opts, { backend: backendWith(capabilities), requestBackend, providerId,
      executionProfile: work, idempotencyKey: "key-1", parentClaim: { agentId: "lead" } });
    return { opts, choice, bodies };
  }

  it("goes to the cloud, also when an agent starts it, and says for which repository", async () => {
    const { opts, choice, bodies } = await run();
    expect(bodies).toEqual([expect.objectContaining({ onlyIfChosen: true, idempotencyKey: "key-1", parentClaim: { agentId: "lead" } })]);
    expect(opts.cloud).toBe(true);
    expect(line(choice)).toBe("Dure chose Codex Cloud, account “work”. Set for owner/name.");
  });

  it.each([
    [{ reason: "unpublished", files: 0, commits: 1 }, "1 commit isn't pushed, so the cloud wouldn't see it."],
    [{ reason: "unmeasured" }, "Dure can't tell how much of its plan account “work” has left, and a task you don't send to the cloud yourself never uses paid usage."],
  ])("stays here with the reason when the cloud can't run it: %j", async (why, words) => {
    const { opts, choice } = await run([], { destination: here(why) });
    expect(opts.cloud).toBeUndefined();
    expect(line(choice)).toBe(`Dure chose this computer: ${words}`);
  });

  it("is an ordinary start while the choice is off, or nothing answers", async () => {
    for (const options of [{ destination: here({ reason: "not_chosen" }) },
      { answer: () => Promise.reject(new Error("no answer")) }, { answer: () => ({ result: { schemaVersion: 2 } }) }]) {
      const { opts, choice, bodies } = await run([], options);
      expect(choice).toBeUndefined();
      expect(opts.cloud).toBeUndefined();
      expect(bodies).toHaveLength(1);
    }
  });

  it("asks nothing for a start that names its place, needs a computer or has an older backend", async () => {
    for (const flags of [["--here"], ["--cloud"], ["--worktree", "fix"], ["--no-worktree"], ["--model", "gpt"], ["--lead"], ["--runtime", "terminal"]]) {
      expect(await run(flags)).toMatchObject({ choice: undefined, bodies: [] });
    }
    expect(await run([], { capabilities: [CHOOSE_PLACE] })).toMatchObject({ choice: undefined, bodies: [] });
    expect(await run([], { providerId: "opencode" })).toMatchObject({ choice: undefined, bodies: [] });
  });

  it("leaves the repeat of a start that Dure kept here to its first plan, and says so", async () => {
    const { opts, choice } = await run([], { answer: () => ({ result: KEPT.repeated }) });
    expect(opts.cloud).toBeUndefined();
    expect(runDestination(opts, { placeChoice: choice }).worktree).toBeUndefined();
    expect(line(choice, undefined, work, { kind: "dedicated", branch: "agent/fix" })).toBe(
      "Dure chose this computer, as when this Run was first sent. It works in its own worktree, branch agent/fix.");
  });

  it("keeps the repeat of an ordinary start ordinary", async () => {
    const { opts, choice } = await run([], { answer: () => ({ result: KEPT.ordinary }) });
    expect(choice).toBeUndefined();
    expect(runDestination(opts, { placeChoice: choice }).worktree).toEqual({ kind: "project_root" });
  });

  it("starts from the commit of the folder it was asked from only where that is why it stays", async () => {
    const base = KEPT.folderCommit;
    const worktree = { kind: "dedicated", branch: "agent/fix", base_commit_sha: base };
    const commits = (await run([], { answer: () => ({ result: KEPT.folderCommits }) })).choice;
    expect(worktreeBase(commits)).toBe(base);
    expect(line(commits, undefined, work, worktree)).toBe("Dure chose this computer: 1 commit isn't pushed, so the cloud wouldn't see it. " +
      "It works in its own worktree from your folder's commit, branch agent/fix.");
    const changes = (await run([], { answer: () => ({ result: KEPT.folderChanges }) })).choice;
    expect(line(changes, undefined, work, worktree)).toBe("Dure chose this computer: 1 changed file and 1 commit aren't pushed, so the cloud wouldn't see them. " +
      "It works in its own worktree from your folder's commit, branch agent/fix. It doesn't have your changed files.");
    // The plan is what counts: an earlier one starts where it did.
    expect(line(commits, undefined, work, { ...worktree, base_commit_sha: "c".repeat(40) })).toContain("own worktree, branch agent/fix.");
    for (const answer of [KEPT.kept, KEPT.repeated, KEPT.ordinary]) {
      expect(worktreeBase((await run([], { answer: () => ({ result: answer }) })).choice)).toBeUndefined();
    }
    const unread = { ...KEPT.folderCommits.destination, why: { ...KEPT.folderCommits.destination.why, baseCommitSha: "main" } };
    expect(worktreeBase((await run([], { destination: unread })).choice)).toBeUndefined();
  });

  it("repeats a start that waits in line with the base it waits with", async () => {
    expect(worktreeBase((await run([], { answer: () => ({ result: KEPT.waiting }) })).choice)).toBe(KEPT.folderCommit);
  });

  it("refuses --here with a cloud option", () => {
    for (const flag of ["--cloud", "--cloud-if-possible"]) {
      expect(cloudRunProblem("codex", parseOpts(["--here", flag], { run: true }))).toContain("not both");
    }
  });

  it.each([
    [[], { reason: "room" }, undefined],
    [["--cloud-if-possible"], { reason: "room" }, undefined],
    [["--cloud-if-possible", "--no-worktree"], { reason: "room" }, { kind: "project_root" }],
    [[], { reason: "not_chosen" }, { kind: "project_root" }],
    [["--here"], { reason: "room" }, { kind: "project_root" }],
    [["--worktree", "fix"], { reason: "room" }, { kind: "dedicated", branch: "agent/fix" }],
  ])("selects the checkout for %j with %j", async (flags, why, worktree) => {
    const { opts, choice } = await run(flags, { destination: here(why) });
    expect(runDestination(opts, { placeChoice: choice }).worktree).toEqual(worktree);
  });
});
