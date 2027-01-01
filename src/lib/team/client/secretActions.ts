// The person's part in a value an agent's command asks for (#2843), through
// this computer's backend, which holds the value in memory: give it,
// take it back, and read where each card's value stands.
import { readHeldSecrets } from "@/lib/team/client/askContract";
import { readTeamError } from "@/lib/team/client/contract";
import { readHostDocument } from "@/lib/team/client/hostDocument";
import { count, type Document, each, moment, record, text } from "@/lib/team/client/wireReaders";
import { conversationOf, type ConversationKey, type GivenSecret, type KeptChoices, type ServerProject, supportsSecretUntil, type TeamOutcome, type TeamSecretActions, type SecretSupport } from "@/lib/team/teamModel";

/** The requests of `team.personal_secret` the person makes, each by the
 * conversation's id on this computer's backend. */
export interface OfferTarget {
	conversation: string;
	agentId: string;
}

export interface SecretCalls {
	preview(check: OfferTarget | { conversation: string; seq: number }): Promise<unknown>;
	sendFirst(target: OfferTarget, label: string, value: string, deadlineMs?: number): Promise<unknown>;
	offer(conversation: string, seq: number, until?: boolean): Promise<unknown>;
	give(conversation: string, seq: number, value: string, deadlineMs?: number): Promise<unknown>;
	takeBack(conversation: string, seq: number): Promise<unknown>;
	notices(): Promise<unknown>;
	told(conversation: string, seq: number): Promise<unknown>;
	held(conversation: string, seq?: number, until?: boolean): Promise<unknown>;
}

/** Which value, or its label once kept, and the project the person was shown. */
export type KeptGive = { shown: string } & ({ entry: string } | { keep: string });

/** The way for values kept on this computer (#4625). */
export interface KeptCalls {
	list(target: Record<string, unknown>): Promise<KeptChoices>;
	give(body: Record<string, unknown>, how: KeptGive): Promise<unknown>;
}

/** The reference and the value are exclusive when using a kept entry. */
export function secretParts(secret: GivenSecret): { field: { value?: string }; choice?: KeptGive } {
	if (typeof secret === "string") return { field: { value: secret } };
	return "entry" in secret
		? { field: {}, choice: { shown: secret.project, entry: secret.entry } }
		: { field: { value: secret.value }, choice: { shown: secret.project, keep: secret.keep } };
}

/** Gives `secret`: a plain one as ever, one that is or will be kept through
 * the app's store, which puts in the value or keeps it. */
function handOver(
	secret: GivenSecret,
	plain: (value: string) => Promise<unknown>,
	body: (value: { value?: string }) => Record<string, unknown>,
	kept?: KeptCalls,
): Promise<unknown> {
	if (typeof secret === "string") return plain(secret);
	const { field, choice } = secretParts(secret);
	if (!kept || !choice) return Promise.reject(new Error("nothing is kept here"));
	return kept.give({ schemaVersion: 1, ...body(field) }, choice);
}

/** A value given and not kept says so beside that it was given. */
const orNotKept = (done: boolean, doc: Document): boolean | Preview =>
	done && text(doc.notKept) ? { taken: true, notice: { reason: `not_kept.${doc.notKept}` } } : done;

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

/** Bind the give to the preview for this opening. A server also binds
 * take-back to the exact offer that was read. */
interface OfferCalls {
	preview(target: OfferTarget): Promise<unknown>;
	offer: SecretCalls["offer"];
	prepare(target: OfferTarget, reply: Document): {
		server?: ServerProject;
		send(label: string, secret: GivenSecret, deadlineMs?: number): Promise<unknown>;
	} | undefined;
	takeBack?(conversation: string, seq: number, binding: string): Promise<unknown>;
}

function unconfirmed(doc: Document, key: ConversationKey) {
	const prior = record(doc.unconfirmed);
	if (!prior || prior.conversation !== conversationOf(key).conversation) return;
	const reason = "secret.unknown";
	if (count(prior.seq) && prior.seq > 0) return { reason, card: { conversation: key, seq: prior.seq } };
	if (moment(prior.untilMs)) return { reason, untilMs: prior.untilMs };
}

export function offerActions(calls: OfferCalls, timed: boolean): Pick<TeamSecretActions, "offer" | "sent"> {
	return {
		offer: async (key, agentId) => {
			const target = { conversation: conversationOf(key).conversation, agentId };
			try {
				const read = readHostDocument(await calls.preview(target), (doc) => ({ doc }));
				if ("refused" in read) return { taken: false, notice: read.refused };
				const notice = unconfirmed(read.doc, key);
				if (notice) return { taken: false, notice };
				const { ready, agent, nowMs } = read.doc;
				const prepared = ready === true && calls.prepare(target, read.doc);
				if (!prepared || !text(agent) || !agent.trim()) return { taken: false, notice: { reason: "unreadable" } };
				return {
					taken: true, agent,
					...(prepared.server && { server: prepared.server }),
					...(timed && moment(nowMs) ? { clock: { nowMs, received: Date.now() } } : {}),
					give: (label, secret, deadlineMs) => outcome(
						() => prepared.send(label, secret, deadlineMs),
						(doc) => {
							const unknown = unconfirmed(doc, key);
							if (unknown) return { taken: false, notice: unknown };
							const card = record(doc.accepted);
							return orNotKept(card?.conversation === target.conversation && count(card.seq) && card.seq > 0 && text(card.submissionId), doc);
						},
					),
				};
			} catch (error) {
				return { taken: false, notice: readTeamError(error).refused };
			}
		},
		sent: async (key, seq) => {
			try {
				const { conversation } = conversationOf(key);
				const answer = await calls.offer(conversation, seq, timed);
				const binding = record(answer)?.binding;
				const nowMs = record(answer)?.nowMs;
				const takeBack = calls.takeBack;
				if (takeBack && (!text(binding) || !binding)) return undefined;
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
					...(takeBack && moment(nowMs) ? { offset: nowMs - Date.now() } : {}),
					...(takeBack && text(binding) ? { takeBack: () => outcome(
						() => takeBack(conversation, seq, binding),
						(doc) => doc.takenBack === true,
					) } : {}),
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

export function createSecretActions(calls: SecretCalls, support: SecretSupport, kept?: KeptCalls): TeamSecretActions {
	const until = supportsSecretUntil(support);
	const release = support === "onSuccess" ? support : "once";
	return {
		release,
		...(support === "sendFirst" || until ? {
			check: (key, seq) => outcome(
				() => calls.preview({ conversation: conversationOf(key).conversation, seq }),
				(doc) => doc.ready === true && until && moment(doc.nowMs) ? { taken: true, nowMs: doc.nowMs } : doc.ready === true,
			),
			...offerActions({
				preview: calls.preview,
				offer: calls.offer,
				prepare: (target) => ({
					send: (label, secret, deadlineMs) => handOver(
						secret,
						(value) => calls.sendFirst(target, label, value, deadlineMs),
						(value) => ({ sendFirst: { target, label, ...value, ...(deadlineMs !== undefined ? { deadlineMs } : {}) } }),
						kept,
					),
				}),
			}, support === "sendFirstUntil"),
		} : {}),
		...(kept ? { kept: (key, target) => kept.list({ conversation: conversationOf(key).conversation, ...target }) } : {}),
		...(until ? { told: (key, seq) => { void calls.told(conversationOf(key).conversation, seq).catch(() => {}); } } : {}),
		give: (key, seq, secret, deadlineMs) => {
			const { conversation } = conversationOf(key);
			return outcome(
				() => handOver(
					secret,
					(value) => calls.give(conversation, seq, value, deadlineMs),
					(value) => ({ give: { conversation, seq, ...value, ...(deadlineMs !== undefined ? { deadlineMs } : {}) } }),
					kept,
				),
				(doc) => orNotKept(doc.given !== undefined, doc),
			);
		},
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
