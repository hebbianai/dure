// What an agent's message asks the person, and which question a message of
// theirs answers (`dure_team::ask`), read at the boundary.
import { count, moment, record, text } from "@/lib/team/client/wireReaders";
import type { TeamAnswers, TeamAsk } from "@/lib/team/teamModel";

const ASK_STATES: ReadonlySet<string> = new Set(["open", "answered", "withdrawn", "passed"]);

export function readAsk(value: unknown): TeamAsk | undefined {
	const doc = record(value);
	if (!doc) return undefined;
	return {
		...(doc.response === undefined ? {} : { response: doc.response }),
		state: text(doc.state) && ASK_STATES.has(doc.state) ? (doc.state as TeamAsk["state"]) : "unknown",
		...(count(doc.settledBy) ? { settledBy: doc.settledBy } : {}),
		...(moment(doc.settledAtMs) ? { settledAtMs: doc.settledAtMs } : {}),
		...(text(doc.otherwise) ? { otherwise: doc.otherwise } : {}),
		...(moment(doc.byMs) ? { byMs: doc.byMs } : {}),
	};
}

export function readAnswers(value: unknown): TeamAnswers | undefined {
	const doc = record(value);
	if (!doc || !count(doc.seq)) return undefined;
	return { seq: doc.seq, ...(doc.value === undefined ? {} : { value: doc.value }) };
}
