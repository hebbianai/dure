// The person's part in a value an agent's command asks for (#2843), through
// this computer's backend, which holds the value in memory: give it,
// take it back, and read where each card's value stands.
import { readHeldSecrets } from "@/lib/team/client/askContract";
import { readTeamError } from "@/lib/team/client/contract";
import { readHostDocument } from "@/lib/team/client/hostDocument";
import { count, type Document, each, moment, record, text } from "@/lib/team/client/wireReaders";
import { conversationOf, supportsSecretUntil, type TeamOutcome, type TeamSecretActions, type SecretSupport } from "@/lib/team/teamModel";

/** The requests of `team.personal_secret` the person makes, each by the
 * conversation's id on this computer's backend. */
interface Target {
	conversation: string;
	agentId: string;
}

export interface SecretCalls {
	preview(check: Target | { conversation: string; seq: number }): Promise<unknown>;
	sendFirst(target: Target, label: string, value: string, deadlineMs?: number): Promise<unknown>;
	offer(conversation: string, seq: number, until?: boolean): Promise<unknown>;
	give(conversation: string, seq: number, value: string, deadlineMs?: number): Promise<unknown>;
	takeBack(conversation: string, seq: number): Promise<unknown>;
	notices(): Promise<unknown>;
	told(conversation: string, seq: number): Promise<unknown>;
	held(conversation: string, seq?: number, until?: boolean): Promise<unknown>;
}

/** What a give or a take-back came to: taken when `done` reads it so. A
 * take-back of a value no longer held is not taken; the card then reads
 * where the value stands. */
type Preview = TeamOutcome<{ nowMs?: number }>;
async function outcome(asked: () => Promise<unknown>, done: (doc: Document) => boolean | Preview): Promise<Preview> {
	let answered: unknown;
	try {
		answered = await asked();
	} catch (error) {
		return { taken: false, notice: readTeamError(error).refused };
	}
	const read = readHostDocument(answered, (doc) => ({ doc }));
	if ("refused" in read) return { taken: false, notice: read.refused };
	const result = done(read.doc);
	if (typeof result !== "boolean") return result;
	return result ? { taken: true } : { taken: false, notice: { reason: "not_held" } };
}

function sendFirstActions(calls: SecretCalls, support: SecretSupport): Pick<TeamSecretActions, "offer" | "check" | "sent"> {
	const timed = support === "sendFirstUntil";
	return {
		check: (key, seq) => outcome(
			() => calls.preview({ conversation: conversationOf(key).conversation, seq }),
			(doc) => doc.ready === true && supportsSecretUntil(support) && moment(doc.nowMs) ? { taken: true, nowMs: doc.nowMs } : doc.ready === true,
		),
		offer: async (key, agentId) => {
			const target = { conversation: conversationOf(key).conversation, agentId };
			try {
				const read = readHostDocument(await calls.preview(target), (doc) => ({ doc }));
				if ("refused" in read) return { taken: false, notice: read.refused };
				const { ready, agent, nowMs } = read.doc;
				if (ready !== true || !text(agent) || !agent.trim()) return { taken: false, notice: { reason: "unreadable" } };
				return {
					taken: true, agent,
					...(timed && moment(nowMs) ? { clock: { nowMs, received: Date.now() } } : {}),
					give: (label, value, deadlineMs) => outcome(
						() => calls.sendFirst(target, label, value, deadlineMs),
						(doc) => {
							const prior = record(doc.unconfirmed);
							if (prior?.conversation === target.conversation && count(prior.seq) && prior.seq > 0)
								return { taken: false, notice: { reason: "secret.unknown", card: { conversation: key, seq: prior.seq } } };
							const card = record(doc.accepted);
							return card?.conversation === target.conversation && count(card.seq) && card.seq > 0 && text(card.submissionId);
						},
					),
				};
			} catch (error) {
				return { taken: false, notice: readTeamError(error).refused };
			}
		},
		sent: async (key, seq) => {
			try {
				const answer = await calls.offer(conversationOf(key).conversation, seq, timed);
				const offer = record(record(answer)?.offer);
				const cards = readHeldSecrets(answer);
				if (!offer || !text(offer.label) || !cards) return undefined;
				const phoneName = offer.source === "phone" && text(offer.phoneName) && offer.phoneName.trim() ? offer.phoneName : undefined;
				if (!phoneName && offer.source !== "computer") return undefined;
				const uses = each(offer.uses, (item) => {
					const use = record(item);
					return use && moment(use.atMs) && text(use.command) ? { atMs: use.atMs, command: use.command } : undefined;
				});
				const history = timed && Array.isArray(offer.uses) && uses.length === offer.uses.length && count(offer.earlier)
					? { uses: uses.reverse(), earlier: offer.earlier } : undefined;
				const held = cards.find((card) => card.seq === seq);
				if (!!held?.timed !== !!history || (offer.uses !== undefined && !history)) return undefined;
				return {
					label: offer.label,
					...(history ? { history } : {}),
					...(phoneName ? { phoneName } : {}),
					held: held ?? "none",
					...(text(offer.command) ? { command: offer.command } : {}),
				};
			} catch {
				return undefined;
			}
		},
	};
}

export function createSecretActions(calls: SecretCalls, support: SecretSupport): TeamSecretActions {
	const until = supportsSecretUntil(support);
	const release = support === "onSuccess" ? support : "once";
	return {
		release,
		...(support === "sendFirst" || until ? sendFirstActions(calls, support) : {}),
		...(until ? { told: (key, seq) => { void calls.told(conversationOf(key).conversation, seq).catch(() => {}); } } : {}),
		give: (key, seq, value, deadlineMs) =>
			outcome(
				() => calls.give(conversationOf(key).conversation, seq, value, deadlineMs),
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
				return readHeldSecrets(await calls.held(conversation, release === "once" ? seq : undefined, until));
			} catch {
				return undefined;
			}
		},
	};
}
