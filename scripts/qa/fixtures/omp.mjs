import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";

export function ompReply(model, { messages, tools }) {
  // Capability probes, titles and composer predictions are separate calls.
  const last = messages.at(-1);
  if (!tools?.length) return { content: "Fixture" };
  if (last.role === "user" && JSON.stringify(last.content).includes("DURE_APPROVAL")) {
    assert(!model.asked, "the command must run only once");
    model.asked = true;
    return { tool: { name: "bash", arguments: JSON.stringify({ command: "echo DURE_ALLOWED" }) } };
  }
  if (last.role !== "tool") return { content: "Fixture" };
  assert(model.asked && !model.release);
  assert.match(JSON.stringify(last.content), /DURE_ALLOWED/u);
  return { content: "DURE_FINISHED", hold() {
    return new Promise((resolve) => { model.release = resolve; });
  } };
}

export async function checkOmpDialog({
  show, screen, enter, verifyHeld, waitFor, model, legacy, clock = () => performance.now(), pause = delay,
}) {
  await waitFor(async () => (await screen()).includes("Allow tool: bash"), "shell approval");
  const opened = clock();
  const state = async () => (await show()).agentRuntimeState;
  const wait = await waitFor(async () => {
    const current = await state();
    return current?.attention === "input_required" && current;
  }, "needs you");
  const elapsed = clock() - opened;
  assert(elapsed <= 1500, "wait took " + elapsed + " ms");
  assert.equal(wait.input_reason, "terminal_dialog");
  assert.equal(wait.activity, "waiting");
  assert.equal(Number(wait.turn_completed_count ?? 0), 0);
  assert.equal(wait.approval_request, undefined);
  assert.equal(wait.question_request, undefined);
  await verifyHeld();
  // omp 19.8.15 ignores keys just after its dialog opens (APPROVE_ARM_MS).
  await pause(1000);
  // A terminal keystroke, never an attention response.
  await enter();
  await waitFor(() => model.release, "allowed command returned to the model");
  const resumed = await state();
  assert.equal(resumed.attention, "none");
  assert.equal(Number(resumed.turn_completed_count ?? 0), 0);
  if (legacy) {
    await waitFor(async () => /Working… ⟦esc⟧[^]*╭── π/u.test(await screen()), "working editor");
  } else {
    assert.equal(resumed.activity, "working");
    assert.equal(resumed.program_status.state, "working");
  }
  model.release();
  if (legacy) {
    // 15.5.0 has no completion report. Check the answer and returned editor.
    await waitFor(async () => {
      const rows = await screen();
      return /DURE_FINISHED[^]*╭── π/u.test(rows) && !rows.includes("⟦esc⟧");
    }, "finished answer");
  } else {
    const finished = await waitFor(async () => {
      const current = await state();
      return current.activity === "waiting" && current;
    }, "finished turn");
    assert.equal(finished.attention, "none");
    assert.equal(finished.program_status.state, "done");
    assert.equal(Number(finished.turn_completed_count), 1);
  }
  return elapsed;
}
