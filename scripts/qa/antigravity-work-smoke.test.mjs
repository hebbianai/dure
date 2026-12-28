import { expect, test } from "vitest";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { prepareProbeHome, exerciseWork, projectSettings, selectedCases } from "./antigravity-work-smoke.mjs";

async function exerciseStandIn(alter = () => {}, lastStep, list) {
  const lines = [];
  const program = {
    async stop() {},
    async start(mode) {
      const pending = [];
      const rows = [];
      let stopped = false;
      let checks = 0;
      function record() {
        const inputs = pending.map((word) => ({
          type: "USER_INPUT",
          status: "DONE",
          created_at: new Date(3000).toISOString(),
          source: "USER_EXPLICIT",
          content: `<USER_REQUEST>\n> ${word}\n</USER_REQUEST>`,
        }));
        alter(mode, inputs);
        rows.push(...inputs);
      }
      return {
        ready: () => !stopped,
        post: (word) => pending.push(word),
        wakes: (words, status) =>
          words.length === 3 && words.every((word, i) => word === pending[i]) &&
          status === (mode === "question" ? "queued_until_next_turn" : "triggered"),
        rows: () => rows,
        lastStarted: () => lastStep,
        finished() {
          if (stopped || checks++ === 0) return false;
          rows.push({ type: "GENERIC", status: "DONE" });
          record();
          return true;
        },
        async stop() {
          stopped = true;
        },
        async resume() {
          if (!stopped) throw new Error("The command is still running");
          stopped = false;
          record();
        },
      };
    },
  };
  const ok = await exerciseWork(program, (line) => lines.push(line), async () => {}, selectedCases(list));
  return { ok, lines };
}

test("the smoke checks the next step, a stopped command and a held question", async () => {
  expect(await exerciseStandIn()).toEqual({
    ok: true,
    lines: ["burst PASS", "resume PASS", "question PASS"],
  });
});

test("the smoke can repeat only the selected cases in order", async () => {
  expect((await exerciseStandIn(undefined, undefined, "resume,resume,question")).lines)
    .toEqual(["resume PASS", "resume PASS", "question PASS"]);
  for (const list of ["", "unknown", "burst,", "resume,other"]) {
    expect(() => selectedCases(list)).toThrow();
  }
});

test("duplicate or reordered explicit inputs fail even after a successful write", async () => {
  const result = await exerciseStandIn((mode, inputs) => {
    if (mode === "burst") inputs.reverse();
    if (mode === "resume") inputs.push(inputs[0]);
  });
  expect(result).toEqual({
    ok: false,
    lines: ["burst FAIL during provider record", "resume FAIL during provider record", "question PASS"],
  });
});

test("the dedicated home trusts just the fresh project and its generated command", () => {
  expect(projectSettings("/qa/project", "qa-wait-1")).toEqual({
    trustedWorkspaces: ["/qa/project"],
    permissions: { allow: ["command(./qa-wait-1)"] },
  });
});

test("the last foreground command must not start before all messages arrive", async () => {
  expect((await exerciseStandIn(undefined, 4000)).ok).toBe(true);
  expect((await exerciseStandIn(undefined, 2000)).ok).toBe(false);
});

test("two queued messages can arrive together, each exactly once", async () => {
  const result = await exerciseStandIn((mode, inputs) => {
    const third = inputs.pop();
    inputs[1].content = inputs[1].content.replace("</USER_REQUEST>",
      third.content.replace("<USER_REQUEST>", ""));
  });
  expect(result.ok).toBe(true);
});

test("the storage probe alone prepares a finished first setup", () => {
  const home = mkdtempSync(join(tmpdir(), "agy-storage-"));
  try {
    prepareProbeHome(home);
    expect(JSON.parse(readFileSync(join(home, ".gemini/antigravity-cli/cache/onboarding.json"), "utf8")))
      .toMatchObject({ onboardingComplete: true });
  } finally {
    rmSync(home, { recursive: true, force: true });
  }
});
