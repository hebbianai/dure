import { record } from "./wire-validation.mjs";

/** A timeline row's body as the agent was given it. A notice of Dure's own is
 * input the agent read, and its `markdown` is those words: the backend gives
 * the same row as this user message to a reader of
 * `agent_conversation.read.v7`, as `dure transcript` is
 * (`AgentTimelineItemBodyV1::for_read` in dure-app). The desktop asks for the
 * newest form, where the row is typed. Read so before any other rule, one
 * conversation is the same transcript in both forms.
 *
 * The notice's kind only words a client's title, so one this version doesn't
 * know reads the same, as an origin the transcript doesn't know leaves its
 * message as it was. A notice without words is a message without them, which
 * the transcript refuses. */
export function bodyAsGiven(body) {
  return record(body) && body.type === "notice"
    ? { type: "message", role: "user", markdown: body.markdown }
    : body;
}
