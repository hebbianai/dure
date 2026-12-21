/**
 * What an agent's `dure notify` asks its person (#2843): a question with
 * choices or fields, which this host's backend keeps with the message
 * (`Question` in crates/dure-app/team/src/ask.rs), why one could not be
 * asked, and withdrawing one the agent asked. The backend's host owns the
 * limits and checks them; this only builds the question and says what it
 * answered.
 */

/** The personal workspace's operations (crates/dure-app/control-plane/src/phone_hub/personal_ops.rs). */
const TEAM_CAPABILITY = "team.v1";

export const ASK_HELP = `--option LABEL asks the person a question with choices: give it 2 to 6
times, and the message's words are the question. The person picks one; with
--many, one or more. --field LABEL[=VALUE] asks for fields to fill in instead,
1 to 4 times, filled in with VALUE where one is given. A label is at most 80
characters, a value at most 1 KiB. Only an agent asks, and only through this
host's Dure backend, which keeps the question with the message. The person
answers on the question's card, or in their own words, and their answer comes
to the agent as their message. The receipt names the question's message:
dure notify --withdraw SEQ withdraws it once it no longer needs an answer.
At most 20 of an agent's questions wait at a time.`;

/**
 * The question `values` asks: `{ ask }`, `{}` for none, or `{ usage }`
 * when the flags don't make one.
 */
export function askFromValues(values) {
  const options = values.option ?? [];
  const fields = values.field ?? [];
  if (options.length > 0 && fields.length > 0) return { usage: "Ask with --option or with --field, not both." };
  if (values.many && options.length === 0) return { usage: "--many goes with --option." };
  const id = (at) => String(at + 1);
  if (options.length > 0) {
    return { ask: { response: {
      kind: "select",
      options: options.map((label, at) => ({ id: id(at), label })),
      minSelections: 1,
      maxSelections: values.many ? options.length : 1,
    } } };
  }
  if (fields.length > 0) {
    return { ask: { response: {
      kind: "fields",
      fields: fields.map((given, at) => {
        const equals = given.indexOf("=");
        if (equals < 0) return { id: id(at), label: given };
        return { id: id(at), label: given.slice(0, equals), value: given.slice(equals + 1) };
      }),
    } } };
  }
  return {};
}

/** What to change, for each reason the host gives for a question it did not take. */
const NOT_ASKED = Object.freeze({
  not_2_to_6_options: "A question has 2 to 6 choices: give --option 2 to 6 times.",
  not_1_to_4_fields: "A question has 1 to 4 fields: give --field 1 to 4 times.",
  empty: "A choice or a field needs a label.",
  too_long: "A choice or a field's label is at most 80 characters, and a field's value at most 1 KiB.",
  not_one_line: "A choice, a field's label and its value are one line each.",
  control_character: "A choice or a field holds a control character.",
  invisible_character: "A choice or a field holds a character nobody sees, or one that reorders text.",
  repeated: "Two choices, or two fields, have the same label.",
  asks_for_secret: "A field is not for a password, a key or a token: leave secrets out of messages.",
  too_many_open: "20 of your questions wait for the person. "
    + "Withdraw one that needs no answer any more first: dure notify --withdraw SEQ.",
});

/** Why the host did not take the question, in one sentence; none for a refusal of anything else. */
export function notAskedWords(refusal) {
  if (refusal?.refused !== "invalid_ask") return undefined;
  return NOT_ASKED[refusal.why] ?? `Dure did not take the question (${refusal.why}).`;
}

/** What the host answered a withdrawal it did not carry out. */
const NOT_WITHDRAWN = Object.freeze({
  not_a_question: (seq) => `Message ${seq} asks nothing.`,
  settled: (seq) => `The question of message ${seq} is answered already.`,
  unknown_message: (seq) => `There is no message ${seq} in your conversation with the person.`,
  denied: (seq) => `Message ${seq} is not one of your own.`,
});

function notWithdrawnWords(refused, seq) {
  const why = refused.code === "invalid_ask" ? refused.why : refused.code;
  const words = NOT_WITHDRAWN[why];
  return words ? words(seq) : `Dure did not withdraw the question of message ${seq} (${why}).`;
}

/** A personal workspace answer: what was done, or the refusal. */
function decided(result) {
  if (result?.refused) return { refused: { code: result.refused.refused, why: result.refused.why } };
  if (result?.refusedAtHome) return { refused: { code: result.refusedAtHome } };
  return { done: result?.answer?.with ?? result?.reply };
}

/**
 * Withdraws the question of message `seq`, one the agent `sender` asked in
 * its conversation with the person: `{ ok: true }`, or `{ code, message }`
 * when it could not. Throws what the transport throws.
 */
export async function withdrawQuestion({ backend, requestBackend, sender, seq }) {
  const send = async (operation, field, value) => (await requestBackend(backend.profile, {
    operation,
    body: { schemaVersion: 1, [field]: value, agent: sender },
    requiredCapabilities: [TEAM_CAPABILITY],
  }, backend.transportOptions)).result;
  const listed = decided(await send("team.personal_query", "query", { read: "recent", kinds: ["dm"], limit: 50 }));
  if (listed.refused) {
    return { code: listed.refused.code, message: `Dure could not find your conversation with the person (${listed.refused.code}).` };
  }
  const own = (listed.done?.items ?? []).filter((item) =>
    item.kind === "dm" && item.with?.length === 1 && item.with[0].kind === "person");
  if (own.length !== 1) {
    return { code: "notify_conversation_unknown", message: "You have no conversation with the person to withdraw a question from." };
  }
  const withdrawn = decided(await send("team.personal_command", "command", {
    do: "set_ask", conversation: own[0].conversation, seq, to: { state: "withdrawn" },
  }));
  if (withdrawn.refused) return { code: withdrawn.refused.code, message: notWithdrawnWords(withdrawn.refused, seq) };
  return { ok: true };
}
