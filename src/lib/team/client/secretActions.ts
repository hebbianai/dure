// The person's part in a value an agent's command asks for (#2843), through
// this computer's backend, which holds the value in memory: give it once,
// take it back, and read where each card's value stands.
import { readHeldSecrets } from "@/lib/team/client/askContract";
import { readTeamError } from "@/lib/team/client/contract";
import { readHostDocument } from "@/lib/team/client/hostDocument";
import type { Document } from "@/lib/team/client/wireReaders";
import { conversationOf, type TeamOutcome, type TeamSecretActions } from "@/lib/team/teamModel";

/** The requests of `team.personal_secret` the person makes, each by the
 * conversation's id on this computer's backend. */
export interface SecretCalls {
	give(conversation: string, seq: number, value: string): Promise<unknown>;
	takeBack(conversation: string, seq: number): Promise<unknown>;
	held(conversation: string, seq?: number): Promise<unknown>;
}

/** What a give or a take-back came to: taken when `done` reads it so. A
 * take-back of a value no longer held is not taken; the card then reads
 * where the value stands. */
async function outcome(asked: () => Promise<unknown>, done: (doc: Document) => boolean): Promise<TeamOutcome> {
	let answered: unknown;
	try {
		answered = await asked();
	} catch (error) {
		return { taken: false, notice: readTeamError(error).refused };
	}
	const read = readHostDocument(answered, (doc) => ({ doc }));
	if ("refused" in read) return { taken: false, notice: read.refused };
	return done(read.doc) ? { taken: true } : { taken: false, notice: { reason: "not_held" } };
}

export function createSecretActions(calls: SecretCalls, release: TeamSecretActions["release"]): TeamSecretActions {
	return {
		release,
		give: (key, seq, value) =>
			outcome(
				() => calls.give(conversationOf(key).conversation, seq, value),
				(doc) => doc.given !== undefined,
			),
		takeBack: (key, seq) =>
			outcome(
				() => calls.takeBack(conversationOf(key).conversation, seq),
				(doc) => doc.takenBack === true,
			),
		held: async (key, seq) => {
			try {
				const { conversation } = conversationOf(key);
				return readHeldSecrets(await calls.held(conversation, release === "once" ? seq : undefined));
			} catch {
				return undefined;
			}
		},
	};
}
