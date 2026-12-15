import { record } from "./wire-validation.mjs";

/** The provider evidence a runtime records about a prompt it held without
 * taking it up (dure-app `AGENT_PROMPT_STATE_EVIDENCE_KIND_V1`). */
const PROMPT_STATE_EVIDENCE = "prompt_state";

const NONE = new Set();

/** The prompts of the running turn, its own and each steer, that reached the
 * provider but that it has not taken up yet, by client message id: the newest
 * `prompt_state` evidence on each says `waiting`. The provider holds such a
 * prompt behind other work, such as a turn of its own or a long tool call,
 * and publishes nothing for one it takes up at once. A steer counts when its
 * message is among `rows`; the turn's own prompt counts even when its message
 * is above them. A prompt whose turn ended waits for nothing.
 *
 * `rows` must end at the timeline's newest row, as a tail read does: an older
 * window can hold a prompt's wait without the row that ended it. The desktop
 * chat and `dure transcript` read the rule from here; the phone's hub
 * projection reads its Rust twin (dure-app `waiting_prompts`). Both are held to
 * `crates/dure-app/testdata/waiting-prompts-v1.json`. */
export function waitingPrompts({ rows, activeTurn }) {
  if (!activeTurn) return NONE;
  const prompts = new Set([activeTurn.clientMessageId]);
  const states = new Map();
  for (const { item } of rows) {
    const { body, clientMessageId } = item;
    if (typeof clientMessageId !== "string") continue;
    // The person's message or Dure's notice: what the agent was given.
    const given = (body.type === "message" && body.role === "user") || body.type === "notice";
    if (item.turnId === activeTurn.turnId && given) {
      prompts.add(clientMessageId);
    } else if (body.type === "provider_evidence" && body.kind === PROMPT_STATE_EVIDENCE) {
      // The newest row decides: one whose value names no state ends a wait.
      states.set(clientMessageId, record(body.value) ? body.value.state : undefined);
    }
  }
  const waiting = [...prompts].filter((id) => states.get(id) === "waiting");
  return waiting.length === 0 ? NONE : new Set(waiting);
}
