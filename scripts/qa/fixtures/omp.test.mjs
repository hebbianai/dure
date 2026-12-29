import assert from "node:assert/strict";
import test from "node:test";
import { checkOmpDialog, ompReply } from "./omp.mjs";

test("only the fixture turn asks for a command and waits after the terminal answer", async () => {
  const model = {};
  const reply = (messages, tools) => ompReply(model, { messages, tools });
  const prompt = { role: "user", content: "DURE_APPROVAL" };
  assert.equal(reply([prompt]).tool, undefined);
  assert.equal(reply([{ role: "user", content: "<composer-prediction>" }], [{}]).tool, undefined);
  assert.equal(reply([prompt], [{}]).tool.name, "bash");
  const answer = reply([prompt, { role: "tool", content: "DURE_ALLOWED" }], [{}]);
  const held = answer.hold();
  model.release();
  await held;
});

test("the smoke answers only a terminal wait, then requires work and one finish", async () => {
  const blocked = { activity: "waiting", attention: "input_required", input_reason: "terminal_dialog" };
  const working = { activity: "working", attention: "none", program_status: { state: "working" } };
  const finished = {
    activity: "waiting", attention: "none", turn_completed_count: "1", program_status: { state: "done" },
  };
  async function run(wait, elapsed, end = finished) {
    let now = 0;
    const states = [wait, working, end];
    const keys = [];
    const model = {};
    await checkOmpDialog({
      async show() { return { agentRuntimeState: states.shift() }; },
      async screen() { return "╭─ Allow tool: bash ─╮"; },
      async verifyHeld() { keys.push("held"); },
      async enter() { keys.push("enter"); model.release = () => keys.push("finish"); },
      async waitFor(observe) {
        const value = await observe();
        assert(value);
        now += elapsed;
        return value;
      },
      model, clock: () => now, pause: async () => keys.push("paused"),
    });
    assert.deepEqual(keys, ["held", "paused", "enter", "finish"]);
    assert.equal(states.length, 0);
  }
  await run(blocked, 1500);
  await assert.rejects(run(blocked, 1501));
  await assert.rejects(run(blocked, 1000, { ...finished, program_status: { state: "idle" } }));
  await assert.rejects(run({ ...blocked, turn_completed_count: "1" }, 1000));
  await assert.rejects(run({ ...blocked, approval_request: {} }, 1000));
});

test("legacy omp returns to its editor before the final spinner disappears", async () => {
  const screens = [
    " Allow tool: bash",
    " ⠙ Working… ⟦esc⟧\n╭── π",
    " DURE_FINISHED\n ⠙ Working… ⟦esc⟧\n╭── π",
    " DURE_FINISHED\n╭── π",
  ];
  const model = {};
  const blocked = { activity: "waiting", attention: "input_required", input_reason: "terminal_dialog" };
  await checkOmpDialog({
    legacy: true, model, pause: async () => {},
    async screen() { return screens.shift(); },
    async show() { return { agentRuntimeState: model.release ? { attention: "none" } : blocked }; },
    async verifyHeld() { assert(!model.release); },
    async enter() { model.release = () => {}; },
    async waitFor(observe, label) {
      for (let i = 0; i < 3; i++) {
        const result = await observe();
        if (result) return result;
      }
      assert.fail(label);
    },
  });
  assert.equal(screens.length, 0);
});
