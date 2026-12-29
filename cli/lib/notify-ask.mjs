/**
 * What an agent's `dure notify` asks its person (#2843): a question with
 * choices or fields, which this host's backend keeps with the message
 * (`Question` in crates/dure-app/team/src/ask.rs), why one could not be
 * asked, and withdrawing one the agent asked. The backend's host owns the
 * limits and checks them; this only builds the question and says what it
 * answered.
 */

import { TEAM_CAPABILITY } from "./workspace-features.mjs";

export const ASK_HELP = `  Only an agent can ask. This host's backend keeps up to 20 pending
  questions per agent. The message is the question. The person can answer
  on the card or in their own words. Their answer comes as a message.
  --option LABEL       Give 2 to 6 choices. The person picks one.
  --many               Allow one or more choices.
  --field LABEL[=VALUE]  Ask for 1 to 4 fields instead. The first = starts
                       the initial value (up to 1 KiB).
  Labels take one line of up to 80 characters.
  --withdraw SEQ       Withdraw the question numbered SEQ on its receipt.
  --otherwise TEXT     Say what you'll do without an answer. Give a deadline
                       within 7 days with --by TIME (18:00 or a date and
                       time with zone) or --in DURATION (30m, 2h, 1d).
  Dure tells you when it passes. The person can still answer later.`;

/** The furthest ahead a question's time may be (`MAX_BY_AHEAD_MS` in crates/dure-app/team/src/ask.rs). */
const MOST_AHEAD_MS = 7 * 24 * 60 * 60 * 1000;
/** The most characters `--otherwise` takes (`MAX_EXPLANATION` there). */
const MOST_OTHERWISE = 280;
const UNIT_MS = Object.freeze({ s: 1000, m: 60_000, h: 3_600_000, d: 86_400_000 });

/** When `--by TIME` or `--in DURATION` says, `{ byMs }`, or `{ usage }`. */
function byFrom({ by, in: within }, now) {
  if (by !== undefined && within !== undefined) return { usage: "Give --by or --in, not both." };
  let at;
  if (within !== undefined) {
    const parts = /^([1-9][0-9]*)([smhd])$/u.exec(within.trim());
    if (!parts) return { usage: "--in takes a duration such as 30m, 2h or 1d." };
    at = now + Number(parts[1]) * UNIT_MS[parts[2]];
  } else {
    const clock = /^([01]?[0-9]|2[0-3]):([0-5][0-9])$/u.exec(by.trim());
    if (clock) {
      // Step through elapsed minutes because the local clock can repeat or skip an hour.
      const hour = Number(clock[1]);
      const minute = Number(clock[2]);
      const next = now - (now % UNIT_MS.m) + UNIT_MS.m;
      for (let ms = next; ms <= now + MOST_AHEAD_MS; ms += UNIT_MS.m) {
        const local = new Date(ms);
        if (local.getHours() === hour && local.getMinutes() === minute) {
          at = ms;
          break;
        }
      }
    } else if (/(?:[zZ]|[+-][0-9]{2}:?[0-9]{2})$/u.test(by.trim())) {
      at = Date.parse(by.trim());
    }
    if (!Number.isFinite(at)) {
      return { usage: "--by takes a time of day such as 18:00, or a date and time with its zone such as 2026-12-24T18:00+09:00." };
    }
  }
  if (!(at > now) || at - now > MOST_AHEAD_MS) return { usage: "The time --by or --in gives is ahead, within the next 7 days." };
  return { byMs: at };
}

/** What the agent goes on with when no answer comes, and by when: `{ later }`, or `{ usage }`. */
function laterFrom(values, now) {
  if (values.otherwise === undefined) {
    return values.by === undefined && values.in === undefined ? {} : { usage: "--by and --in go with --otherwise." };
  }
  if (values.by === undefined && values.in === undefined) return { usage: "--otherwise goes with --by TIME or --in DURATION." };
  if (values.permission) return { usage: "A question that asks leave says nothing of what happens without it." };
  if (!values.option && !values.field) return { usage: "--otherwise goes with --option or --field." };
  const otherwise = values.otherwise.trim();
  if (!otherwise) return { usage: "--otherwise says what you go on with: give it words." };
  if (/[\r\n\t]/u.test(otherwise)) return { usage: "--otherwise is one line, without tabs." };
  if ([...otherwise].length > MOST_OTHERWISE) return { usage: `--otherwise is at most ${MOST_OTHERWISE} characters.` };
  const when = byFrom(values, now);
  return when.usage ? when : { later: { otherwise, byMs: when.byMs } };
}

/**
 * The question `values` asks: `{ ask }`, `{}` for none, or `{ usage }`
 * when the flags don't make one.
 */
export function askFromValues(values, now = Date.now()) {
  const options = values.option ?? [];
  const fields = values.field ?? [];
  if (options.length > 0 && fields.length > 0) return { usage: "Ask with --option or with --field, not both." };
  if (values.many && options.length === 0) return { usage: "--many goes with --option." };
  const { later, usage } = laterFrom(values, now);
  if (usage) return { usage };
  const id = (at) => String(at + 1);
  // Leave is asked each time: nothing the person decided answers it (#2846).
  const besides = { ...(values.permission ? { permission: true } : {}), ...later };
  if (options.length > 0) {
    return { ask: { ...besides, response: {
      kind: "select",
      options: options.map((label, at) => ({ id: id(at), label: label.trim() })),
      minSelections: 1,
      maxSelections: values.many ? options.length : 1,
    } } };
  }
  if (fields.length > 0) {
    return { ask: { ...besides, response: {
      kind: "fields",
      // `Day=` fills in nothing, as `Day` does.
      fields: fields.map((given, at) => {
        const equals = given.indexOf("=");
        const label = (equals < 0 ? given : given.slice(0, equals)).trim();
        const value = equals < 0 ? "" : given.slice(equals + 1);
        return { id: id(at), label, ...(value.trim() ? { value } : {}) };
      }),
    } } };
  }
  // Asked in words, which the person answers in theirs: a message, which
  // nothing holds back, so asking leave changes nothing in it.
  return {};
}

/** What to change, for each reason the host gives for a question it did not take. */
const NOT_ASKED = Object.freeze({
  not_2_to_6_options: "A question has 2 to 6 choices: give --option 2 to 6 times.",
  not_1_to_4_fields: "A question has 1 to 4 fields: give --field 1 to 4 times.",
  empty: "A choice or a field needs a label.",
  too_long: "A choice or a field's label is at most 80 characters, and a field's value at most 1 KiB.",
  not_one_line: "A choice or a field's label is one line, without tabs.",
  control_character: "A choice or a field holds a control character.",
  invisible_character: "A choice, a field or --otherwise holds a character nobody sees, or one that reorders text.",
  repeated: "Two choices, or two fields, have the same label.",
  asks_for_secret: "A field is not for a password, a key or a token: a command that needs one gets it with dure secret run.",
  permission_otherwise: "A question that asks leave says nothing of what happens without it.",
  otherwise_by: "--otherwise goes with --by or --in, a time within the next 7 days.",
  no_default_yet: "This host's Dure backend passes no question yet: update Dure on this host, or ask without --otherwise.",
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

/** The most pages of an agent's direct messages read to find the one with its person. */
const MOST_PAGES = 40;

/** What the backend's answer came to: what was done, or a refusal. */
function decided(result) {
  if (result?.refused) {
    return { refused: { code: result.refused.refused, why: result.refused.why } };
  }
  if (result?.refusedAtHome) return { refused: { code: result.refusedAtHome, atHome: true } };
  return { done: result?.answer?.with ?? result?.reply };
}

/** The agent's direct messages, newest first, page by page, up to the one with its person. */
async function personsConversation(send) {
  let after;
  for (let page = 0; page < MOST_PAGES; page += 1) {
    const listed = decided(await send("team.personal_query", "query", {
      read: "recent", kinds: ["dm"], limit: 50, ...(after ? { after } : {}),
    }));
    if (listed.refused) return listed;
    const own = (listed.done?.items ?? []).find((item) =>
      item.kind === "dm" && item.with?.length === 1 && item.with[0].kind === "person");
    if (own) return { conversation: own.conversation };
    after = listed.done?.next;
    if (!after) return {};
  }
  return {};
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
  const found = await personsConversation(send);
  if (found.refused) {
    return { code: found.refused.code, message: `Dure could not find your conversation with the person (${found.refused.code}).` };
  }
  if (!found.conversation) {
    // No conversation means no such message: the host's own unknown_message, as a withdrawal it refused.
    return { code: "unknown_message", message: notWithdrawnWords({ code: "unknown_message" }, seq) };
  }
  const withdrawn = decided(await send("team.personal_command", "command", {
    do: "set_ask", conversation: found.conversation, seq, to: { state: "withdrawn" },
  }));
  if (withdrawn.refused) return { code: withdrawn.refused.code, message: notWithdrawnWords(withdrawn.refused, seq) };
  return { ok: true };
}
