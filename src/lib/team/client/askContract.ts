// What an agent's message asks the person, and which question a message of
// theirs answers (`dure_team::ask`), read at the boundary. A form this build
// cannot draw reads as `unknown`, never as a card with nothing in it.
import { count, each, moment, record, text } from "@/lib/team/client/wireReaders";
import type {
	TeamAnswerValue,
	TeamAnswers,
	TeamAsk,
	TeamAskField,
	TeamAskOption,
	TeamAskResponse,
	TeamHeldSecret,
	TeamMessage,
} from "@/lib/team/teamModel";

const ASK_STATES: ReadonlySet<string> = new Set(["open", "answered", "withdrawn", "passed"]);
const HELD_STATES: ReadonlySet<string> = new Set(["held", "used", "taken_back", "time_up", "stopped"]);
/** The most fields one question asks (`dure_team::ask`). */
const MOST_FIELDS = 4;

const nonEmpty = (value: unknown): value is string => text(value) && value !== "";

function readOption(value: unknown): TeamAskOption | undefined {
	const doc = record(value);
	if (!doc || !nonEmpty(doc.id) || !nonEmpty(doc.label)) return undefined;
	return {
		id: doc.id,
		label: doc.label,
		...(text(doc.descriptionMarkdown) ? { descriptionMarkdown: doc.descriptionMarkdown } : {}),
	};
}

function readField(value: unknown): TeamAskField | undefined {
	const doc = record(value);
	if (!doc || !nonEmpty(doc.id) || !nonEmpty(doc.label)) return undefined;
	return { id: doc.id, label: doc.label, ...(text(doc.value) ? { value: doc.value } : {}) };
}

/** All of `value` read by `read`, or nothing when any item can't be: a card
 * missing one of its choices would offer a different question. */
function all<T>(value: unknown, read: (item: unknown) => T | undefined): T[] | undefined {
	if (!Array.isArray(value)) return undefined;
	const items = each(value, read);
	return items.length === value.length ? items : undefined;
}

function readResponse(value: unknown): TeamAskResponse {
	const doc = record(value);
	if (doc?.kind === "select") {
		const options = all(doc.options, readOption);
		const { minSelections: least, maxSelections: most } = doc;
		if (options?.length && count(least) && count(most) && least <= most && most <= options.length)
			return { kind: "select", options, minSelections: least, maxSelections: most };
	}
	if (doc?.kind === "fields") {
		const fields = all(doc.fields, readField);
		if (fields?.length && fields.length <= MOST_FIELDS) return { kind: "fields", fields };
	}
	if (doc?.kind === "secret") {
		// All a phone is sent of a secret (#3487).
		if (Object.keys(doc).length === 1) return { kind: "secretElsewhere" };
		// A card that leaves out its command or folder would ask for a value
		// without saying what gets it.
		const { label, name, command, folder } = doc;
		if (nonEmpty(label) && nonEmpty(name) && nonEmpty(command) && nonEmpty(folder))
			return { kind: "secret", label, name, command, folder };
	}
	return { kind: "unknown" };
}

const MAX_CHOICE_LENGTH = 80;

/** An ask takes precedence over an offer. Never shorten the list or change
 * the words a press will send. Count Unicode code points as the host does. */
export function readQuestion(doc: Record<string, unknown>): Pick<TeamMessage, "ask" | "choices"> {
	if (doc.ask !== undefined && doc.ask !== null) {
		const ask = readAsk(doc.ask);
		return ask ? { ask } : {};
	}
	const { choices } = doc;
	if (!Array.isArray(choices) || choices.length < 2 || choices.length > 6) return {};
	const seen = new Set<string>();
	for (const choice of choices) {
		// Bound the allocation before counting a string with surrogate pairs.
		if (!text(choice) || choice.length > 2 * MAX_CHOICE_LENGTH) return {};
		if ([...choice].length > MAX_CHOICE_LENGTH || /[\r\n\v\f\u0085\u2028\u2029]/u.test(choice)) return {};
		const label = choice.trim();
		if (!label || seen.has(label)) return {};
		seen.add(label);
	}
	return { choices };
}

export function readAsk(value: unknown): TeamAsk | undefined {
	const doc = record(value);
	if (!doc) return undefined;
	return {
		...(doc.response === undefined ? {} : { response: readResponse(doc.response) }),
		state: text(doc.state) && ASK_STATES.has(doc.state) ? (doc.state as TeamAsk["state"]) : "unknown",
		...(count(doc.settledBy) ? { settledBy: doc.settledBy } : {}),
		...(moment(doc.settledAtMs) ? { settledAtMs: doc.settledAtMs } : {}),
		...(text(doc.otherwise) ? { otherwise: doc.otherwise } : {}),
		...(moment(doc.byMs) ? { byMs: doc.byMs } : {}),
		...(doc.permission === true ? { permission: true as const } : {}),
		...(text(doc.project) && doc.project !== "" ? { project: doc.project } : {}),
	};
}

/** What was chosen or filled in. A value of a form this build doesn't know
 * is still a value: it doesn't read as words. */
function readValue(value: unknown): TeamAnswerValue {
	const doc = record(value);
	if (doc?.kind === "select") {
		const optionIds = all(doc.optionIds, (id) => (text(id) ? id : undefined));
		if (optionIds) return { kind: "select", optionIds };
	}
	if (doc?.kind === "fields") {
		const values = all(doc.values, (item) => {
			const entry = record(item);
			return entry && text(entry.id) && text(entry.value) ? { id: entry.id, value: entry.value } : undefined;
		});
		if (values) return { kind: "fields", values };
	}
	if (doc?.kind === "secret" && typeof doc.given === "boolean") return { kind: "secret", given: doc.given };
	return { kind: "unknown" };
}

export function readAnswers(value: unknown): TeamAnswers | undefined {
	const doc = record(value);
	if (!doc || !count(doc.seq)) return undefined;
	return { seq: doc.seq, ...(doc.value === undefined ? {} : { value: readValue(doc.value) }) };
}

function readHeldSecret(value: unknown): TeamHeldSecret | undefined {
	const doc = record(value);
	if (!doc || !count(doc.seq) || !moment(doc.givenAtMs) || !moment(doc.untilMs)) return undefined;
	return {
		seq: doc.seq,
		givenAtMs: doc.givenAtMs,
		untilMs: doc.untilMs,
		...(doc.timed === true ? { timed: true as const } : {}),
		...(doc.state === "held" && text(doc.phoneName) && doc.phoneName.trim() ? { phoneName: doc.phoneName } : {}),
		state: text(doc.state) && HELD_STATES.has(doc.state) ? (doc.state as TeamHeldSecret["state"]) : "unknown",
		...(moment(doc.endedAtMs) ? { endedAtMs: doc.endedAtMs } : {}),
	};
}

/** The cards in `team.personal_secret`'s `held` answer (#2843), each that
 * reads; undefined for an answer that doesn't. */
export function readHeldSecrets(value: unknown): readonly TeamHeldSecret[] | undefined {
	const cards = record(value)?.cards;
	return Array.isArray(cards) ? each(cards, readHeldSecret) : undefined;
}

/** Which message it is a newer version of, and the one sent after it
 * (#4573). */
export function readVersion(doc: Record<string, unknown>): Pick<TeamMessage, "replaces" | "replacedBy"> {
	const first = record(doc.replaces)?.first;
	return {
		...(count(first) ? { replaces: { first } } : {}),
		...(count(doc.replacedBy) ? { replacedBy: doc.replacedBy } : {}),
	};
}
