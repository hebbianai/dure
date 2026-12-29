// `dure run --lead` is one line in cmdRun — the prompt becomes
// leadRunPrompt(goal) — so the contract worth pinning is the brief itself: it
// carries the goal verbatim, it sends the agent to the bundled guide under
// the name the CLI serves it as, it names the worker gate the lead must check
// for, it carries the review merge policy only when asked (so the default
// prompt is unchanged), and it leaves an ordinary goal room inside the 16 KiB
// prompt the backend accepts. The CLI-level checks here never reach a backend: help, and
// the refusals that happen before one is selected. The end-to-end check that
// the backend sees the composed prompt (and never the bare goal) sits beside
// the other run receipts in scripts/dure-cli-agent-spawn.test.mjs.
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, describe, expect, it } from "vitest";
import {
  LEAD_APPROVED_LABEL,
  LEAD_MERGE_POLICIES,
  LEAD_SKILL_NAME,
  leadRunPrompt,
} from "../cli/lib/lead-run-prompt.mjs";
import { MERGE_STEPS, WORKER_BRIEF } from "../cli/lib/lead-worker-brief.mjs";
import { MAX_RUN_PROMPT_BYTES } from "../cli/lib/run-prompt.mjs";
import { scriptTestEnvironment } from "./lib/script-test-environment.mjs";

const repoRoot = fileURLToPath(new URL("..", import.meta.url));
const cliPath = join(repoRoot, "cli", "dure.mjs");
const skillPath = join(repoRoot, "cli", "skills", LEAD_SKILL_NAME, "SKILL.md");

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

/** Runs the CLI with a disposable home and no backend profiles, so any
 *  command that gets past argument validation fails loudly instead of
 *  touching the developer's real state. */
function isolatedCli(args, input) {
  const root = mkdtempSync(join(tmpdir(), "dure-lead-run-"));
  roots.push(root);
  const env = scriptTestEnvironment({
    HOME: root,
    DURE_HOME: join(root, "dure-home"),
    HMUX_DISCOVERY_ROOT: join(root, "discovery"),
    DURE_APP_CHANNEL: "stable",
  });
  return { ...spawnSync(process.execPath, [cliPath, ...args], { cwd: root, encoding: "utf8", env, input }), env };
}

describe("leadRunPrompt", () => {
  it("carries the goal verbatim after the brief", () => {
    const goal = "Close the three open onboarding issues.\nCap: 2 workers.";
    const prompt = leadRunPrompt(goal);
    expect(prompt.endsWith(`Goal:\n${goal}`)).toBe(true);
    expect(prompt.indexOf(goal)).toBeGreaterThan(0);
  });

  it("starts with the goal's first words, which name a Run nobody named", () => {
    for (const [goal, title] of [
      ["Close the open issues.\nCap: 2 workers.", "Close the open issues."],
      ["\n/ship the release", "ship the release"],
      ["g".repeat(200), "g".repeat(80)],
    ]) {
      expect(leadRunPrompt(goal).split("\n\n")[0]).toBe(title);
    }
    expect(leadRunPrompt("!!!")).toMatch(/^You are the lead agent/);
  });

  it("trims only the goal's surrounding whitespace", () => {
    expect(leadRunPrompt("  ship it \n")).toBe(leadRunPrompt("ship it"));
    expect(leadRunPrompt("a  b")).toContain("a  b");
  });

  it("sends the agent to a guide the CLI actually ships, by its served name", () => {
    expect(leadRunPrompt("goal")).toContain(`dure skills get ${LEAD_SKILL_NAME}`);
    expect(existsSync(skillPath)).toBe(true);
    expect(readFileSync(skillPath, "utf8")).toMatch(new RegExp(`^name:\\s*${LEAD_SKILL_NAME}\\s*$`, "m"));
  });

  it("names the not-started gate and the escalation label the guide relies on", () => {
    const prompt = leadRunPrompt("goal");
    for (const marker of ["prompt_delivery_uncertain", "startup_gate", "input_required", "needs:founder"]) {
      expect(prompt).toContain(marker);
    }
    expect(prompt).toContain("do not implement work items yourself");
  });

  it("ends the Run on the tracking issue, not with a summary in the session", () => {
    const prompt = leadRunPrompt("goal");
    for (const marker of ["tracking comment", "tracking issue", "gh issue comment", "same turn"]) {
      expect(prompt).toContain(marker);
    }
  });

  it("leaves an ordinary goal room inside the run prompt limit", () => {
    const briefBytes = Buffer.byteLength(leadRunPrompt("x"), "utf8") - 1;
    expect(briefBytes).toBeLessThan(2048);
    expect(Buffer.byteLength(leadRunPrompt("g".repeat(8 * 1024)), "utf8")).toBeLessThanOrEqual(MAX_RUN_PROMPT_BYTES);
  });

  it.each(["", "   ", "\n\t", undefined, 42])("refuses a blank or non-string goal %j", (goal) => {
    expect(() => leadRunPrompt(goal)).toThrow(/goal/);
  });

  it("keeps the default prompt free of any merge-policy text", () => {
    expect(LEAD_MERGE_POLICIES).toEqual(["auto", "review"]);
    expect(leadRunPrompt("goal", { mergePolicy: "auto" })).toBe(leadRunPrompt("goal"));
    expect(leadRunPrompt("goal", {})).toBe(leadRunPrompt("goal"));
    expect(leadRunPrompt("goal")).not.toContain("Merge policy");
  });

  it("puts the review gate in the brief, ahead of the goal, under the review policy", () => {
    const goal = "Close the open onboarding issues.";
    const prompt = leadRunPrompt(goal, { mergePolicy: "review" });
    expect(prompt.endsWith(`Goal:\n${goal}`)).toBe(true);
    const gate = prompt.indexOf("Merge policy: review.");
    expect(gate).toBeGreaterThan(prompt.indexOf(`dure skills get ${LEAD_SKILL_NAME}`));
    expect(gate).toBeLessThan(prompt.indexOf("Goal:\n"));
    for (const marker of ["from the first dispatch", "no worker merges", LEAD_APPROVED_LABEL, "never approve or label one yourself", "awaiting review counts as finished for the close-out"]) {
      expect(prompt).toContain(marker);
    }
    const briefBytes = Buffer.byteLength(leadRunPrompt("x", { mergePolicy: "review" }), "utf8") - 1;
    expect(briefBytes).toBeLessThan(2048);
  });

  it.each(["", "manual", "REVIEW", null, 1])("refuses an unknown merge policy %j", (mergePolicy) => {
    expect(() => leadRunPrompt("goal", { mergePolicy })).toThrow(/merge-policy/);
  });
});

describe("dure-lead guide merge policies", () => {
  const guide = readFileSync(skillPath, "utf8");

  it("asks the lead to choose the policy before the first dispatch, with review winning", () => {
    expect(guide).toContain("Decide the merge policy, before the first dispatch");
    expect(guide).toContain("`Merge policy: review`");
    expect(guide).toContain("`dure run --lead --merge-policy review`");
    expect(guide).toContain("When either asks for review, review\n    wins.");
    expect(guideSection(1)).toContain("dure lead labels");
    expect(guideSection(1)).toContain("--merge-policy review");
    expect(guideSection(1)).not.toContain("gh label create");
    expect(guideSection(1)).not.toContain("gh api graphql");
  });

  it("fills the worker's merge step from the policy instead of hard-coding self-merge", () => {
    expect(WORKER_BRIEF).toContain("If it fails for a real reason, fix it and push. <MERGE>");
    expect(Object.keys(MERGE_STEPS)).toEqual(["auto", "queue", "review"]);
    const { auto, queue, review } = MERGE_STEPS;
    expect(auto).toContain("gh pr merge <pr> --squash --delete-branch");
    expect(queue).toContain("enqueuePullRequest");
    expect(queue).toContain("never use `gh pr merge`");
    expect(review).toContain("do not merge");
    expect(review).not.toContain("gh pr merge");
    expect(WORKER_BRIEF).not.toContain("gh pr merge");
  });

  it("directs the lead to generate the brief and read the queue decision from JSON", () => {
    expect(guideSection(3)).toMatch(/dure lead brief 123 .* > brief-123\.md/);
    expect(guideSection(3)).toContain("> brief-123.md &&\ngh issue edit 123 --repo OWNER/REPO --add-label lead:claimed &&\ndure run");
    expect(guideSection(3)).toContain("--worktree work-123-2");
    expect(guideSection(6)).toContain("mergeQueue");
    expect(guideSection(6)).toContain("dure lead brief");
    expect(guideSection(6)).toContain("--json");
    expect(guide).not.toContain("You are a worker agent");
    expect(guideSection(7)).toMatch(/dure lead`.*stop/s);
  });

  it("names the approval signals and forbids the lead from approving its own way through", () => {
    const merge = guide.slice(guide.indexOf("## 6. Merge and report"), guide.indexOf("## 7. The worker brief"));
    expect(merge).toContain('`reviewDecision: "APPROVED"`');
    expect(merge).toContain(LEAD_APPROVED_LABEL);
    expect(merge).toContain("never merge one that is green but unapproved");
    expect(merge).toContain("awaiting review");
  });
});

/** The text of one numbered section of the lead guide, from its `## <n>.`
 *  heading up to the next numbered one (fenced examples inside a section,
 *  such as the report template, carry their own `## ` lines). */
function guideSection(number) {
  const guide = readFileSync(skillPath, "utf8");
  const start = guide.indexOf(`\n## ${number}. `);
  expect(start, `section ${number} of the lead guide`).toBeGreaterThan(-1);
  const end = guide.indexOf(`\n## ${number + 1}. `, start);
  return guide.slice(start, end === -1 ? undefined : end);
}

describe("the lead guide closes out on the tracking issue", () => {
  it("keeps the tracking comment's id so it can be edited in place", () => {
    const split = guideSection(2);
    expect(split).toContain("gh issue comment TRACKING --repo OWNER/REPO --body-file plan.md");
    expect(split).toContain("gh api -X PATCH repos/OWNER/REPO/issues/comments/COMMENT_ID -F body=@plan.md");
  });

  it("hands the end of the loop straight to the closing steps", () => {
    const loop = guideSection(4);
    expect(loop).toContain("closing steps in §6");
    expect(loop).toContain("same turn");
  });

  it("re-checks GitHub, edits the tracking comment, then posts the report, in that order", () => {
    const close = guideSection(6);
    const order = [
      "gh pr list --repo OWNER/REPO --head agent/work-",
      "gh api -X PATCH repos/OWNER/REPO/issues/comments/COMMENT_ID -F body=@plan.md",
      "gh issue comment TRACKING --repo OWNER/REPO --body-file report.md",
    ].map((step) => close.indexOf(step));
    for (const at of order) expect(at).toBeGreaterThan(-1);
    expect([...order].sort((a, b) => a - b)).toEqual(order);
  });
});

describe("dure run --lead", () => {
  it("documents --lead in run help without selecting a backend", () => {
    const result = isolatedCli(["run", "--help"]);
    expect(result.status, `${result.stdout}\n${result.stderr}`).toBe(0);
    expect(result.stdout).toContain("[--lead [--merge-policy auto|review]]");
    expect(result.stdout).toContain("--prompt-file -");
    expect(result.stdout).toContain(`dure skills get ${LEAD_SKILL_NAME}`);
    expect(result.stdout).toContain(LEAD_APPROVED_LABEL);
    expect(existsSync(result.env.DURE_HOME)).toBe(false);
  });

  it.each([
    ["missing path", ["run", "--prompt-file"]],
    ["missing file", ["run", "--prompt-file", "absent.txt"]],
    ["directory", ["run", "--prompt-file", "."]],
    ["empty goal", ["run", "--lead", "--prompt-file", "-"], "   \n"],
    ["invalid UTF-8", ["run", "--prompt-file", "-"], Buffer.from([0xff])],
    ["two sources", ["run", "--prompt-file", "-", "--prompt-file", "goal.md"]],
    ["positional text", ["run", "brief", "--prompt-file", "-"]],
    ["legacy prompt", ["spawn", "--prompt", "brief", "--prompt-file", "-"]],
    ["status", ["spawn", "status", "--operation-id", "id", "--prompt-file", "-"]],
  ])("refuses --prompt-file with %s before selecting a backend", (_, args, input) => {
    const result = isolatedCli(args, input);
    expect(result.status).toBe(2);
    expect(result.stderr).toContain("--prompt-file");
    expect(result.stdout).toBe("");
    expect(existsSync(result.env.DURE_HOME)).toBe(false);
  });

  it("reports unreadable prompt files as a CLI error in JSON mode", () => {
    const result = isolatedCli(["run", "--json", "--prompt-file", "missing.md"]);
    expect(result.status).toBe(2);
    expect(JSON.parse(result.stderr)).toMatchObject({
      kind: "dure.run.error", error: { code: "run_prompt_input_failed" },
    });
    expect(result.stdout).toBe("");
    expect(existsSync(result.env.DURE_HOME)).toBe(false);
  });

  it("refuses --lead without a goal before selecting a backend", () => {
    const result = isolatedCli(["run", "--lead", "--json"]);
    expect(result.status).toBe(1);
    expect(result.stdout).toBe("");
    expect(result.stderr).toContain("dure run");
    expect(result.stderr).toContain("--lead");
    expect(existsSync(join(result.env.DURE_HOME, "backend-profiles.json"))).toBe(false);
  });

  it.each([
    [["run", "--merge-policy", "review", "--json", "close the open issues"], "--merge-policy needs --lead."],
    [["run", "--lead", "--merge-policy", "manual", "--json", "close the open issues"], "--merge-policy is auto or review."],
    [["run", "--lead", "--merge-policy", "", "--json", "close the open issues"], "--merge-policy is auto or review."],
    [["run", "--lead", "--json", "--merge-policy"], "--merge-policy is auto or review."],
  ])("refuses a misplaced or unknown --merge-policy before selecting a backend: %j", (args, problem) => {
    const result = isolatedCli(args);
    expect(result.status).toBe(1);
    expect(result.stdout).toBe("");
    expect(result.stderr).toBe(`${problem}\nThe options: dure run --help\n`);
    expect(existsSync(join(result.env.DURE_HOME, "backend-profiles.json"))).toBe(false);
  });

  it.each([
    [["spawn", "--lead", "close the open issues"], "--lead"],
    [["spawn", "--lead", "--prompt", "close the open issues"], "--lead"],
    [["spawn", "--lead", "--merge-policy", "review", "close the open issues"], "--lead"],
    [["spawn", "--reuse", "--project", "p", "--name", "a", "--merge-policy", "review"], "--merge-policy"],
  ])("refuses lead options on the legacy spawn entry point: %j", (args, flag) => {
    const result = isolatedCli(args);
    expect(result.status).toBe(2);
    expect(result.stdout).toBe("");
    expect(result.stderr).toContain(`${flag} is an option of dure run, not of dure spawn.`);
    expect(existsSync(join(result.env.DURE_HOME, "backend-profiles.json"))).toBe(false);
  });
});
