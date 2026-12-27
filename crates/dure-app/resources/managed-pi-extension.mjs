import { randomUUID } from "node:crypto";
import { existsSync } from "node:fs";
import { managedFence, managedStateReport, sendManagedReport } from "./managed-hook-report.mjs";

const runtime = "__DURE_HMUX_RUNTIME_EXECUTABLE__";

// Pi owns activity; this extension only carries its events to the existing
// exact-generation Host report boundary. No provider config is rewritten.
export default function (pi) {
  const fence = managedFence(process.env);
  if (!fence) return;

  let delivery = Promise.resolve();
  const report = (event, ctx) => {
    const working = event.type === "agent_start" || !ctx.isIdle();
    const session = ctx.sessionManager;
    const leaf = session.getLeafEntry();
    const completed = event.type === "agent_settled" && !working
      && leaf?.type === "message" && leaf.message.role === "assistant"
      && ["stop", "length"].includes(leaf.message.stopReason);
    const conversation = session.getSessionId();
    const transcript = session.getSessionFile();
    const request = managedStateReport(fence, {
      request_id: randomUUID(), activity: working ? "working" : "waiting", attention: "none",
      turn_completed: completed,
      ...(completed ? { turn_completion_id: `${conversation}:${leaf.id}` } : {}),
      // Pi allocates a path before it persists a conversation. Only an
      // existing transcript can be resumed by a later managed launch.
      ...(transcript && existsSync(transcript) ? {
        conversation_identity: { provider_id: "pi", conversation_id: conversation },
      } : {}),
    });
    // Preserve event order even when Pi emits a notification concurrently.
    // Each report has one bounded child, with no retry or independent timer.
    delivery = delivery.then(() => sendManagedReport(runtime, request)).catch(() => {});
    return delivery;
  };
  for (const event of ["session_start", "model_select", "thinking_level_select", "agent_start", "agent_settled"]) {
    pi.on(event, report);
  }
  pi.on("session_shutdown", () => delivery);
}
