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
} from "@/lib/team/teamModel";

const ASK_STATES: ReadonlySet<string> = new Set(["open", "answered", "withdrawn", "passed"]);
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
	// All a phone is sent of a secret. One with anything more is a card, which
	// this build can't draw.
	if (doc?.kind === "secret" && Object.keys(doc).length === 1) return { kind: "secretElsewhere" };
	return { kind: "unknown" };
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
	return { kind: "unknown" };
}

export function readAnswers(value: unknown): TeamAnswers | undefined {
	const doc = record(value);
	if (!doc || !count(doc.seq)) return undefined;
	return { seq: doc.seq, ...(doc.value === undefined ? {} : { value: readValue(doc.value) }) };
}
