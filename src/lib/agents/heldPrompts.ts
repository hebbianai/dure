import { t } from "@/lib/i18n";
import type {
	HmuxAgentRuntimeState,
	HmuxHeldPromptSender,
	HmuxHeldPrompts,
} from "@/lib/ipc/hmuxContracts";

const record = (value: unknown): value is Record<string, unknown> =>
	typeof value === "object" && value !== null && !Array.isArray(value);

/** The Host's bounds: five senders, each identity 256 UTF-8 bytes. */
const MAX_HELD_SENDERS = 5;
const MAX_HELD_SENDER_BYTES = 256;
const encoder = new TextEncoder();

const identity = (value: unknown): value is string | undefined =>
	value === undefined ||
	(typeof value === "string" &&
		value.length > 0 &&
		encoder.encode(value).length <= MAX_HELD_SENDER_BYTES &&
		!/\p{Cc}/u.test(value));

/** The senders beside a count, or undefined when any of them is malformed:
 * at most five, each with at least one message and at most one of a
 * plain-text identity or the answers mark, together no more than the
 * count. */
function parseHeldSenders(
	value: unknown,
	count: number,
): readonly HmuxHeldPromptSender[] | undefined {
	if (!Array.isArray(value) || value.length > MAX_HELD_SENDERS)
		return undefined;
	const senders: HmuxHeldPromptSender[] = [];
	let named = 0;
	for (const sender of value) {
		const answer = sender?.decisionAnswer === true;
		if (
			!record(sender) ||
			!Number.isSafeInteger(sender.messages) ||
			(sender.messages as number) < 1 ||
			!identity(sender.agentId) ||
			!identity(sender.label) ||
			(sender.decisionAnswer !== undefined && !answer) ||
			[sender.agentId !== undefined, sender.label !== undefined, answer].filter(
				Boolean,
			).length > 1
		)
			return undefined;
		named += sender.messages as number;
		senders.push({
			...(sender.agentId === undefined ? {} : { agentId: sender.agentId }),
			...(sender.label === undefined ? {} : { label: sender.label }),
			...(answer ? { decisionAnswer: true as const } : {}),
			messages: sender.messages as number,
		});
	}
	return senders.length > 0 && named <= count ? senders : undefined;
}

/** Optional presentation from newer Hosts must never invalidate the Host's
 * semantic state: anything malformed is simply absent, and malformed
 * senders leave the count without them. */
export function parseHeldPrompts(value: unknown): HmuxHeldPrompts | undefined {
	if (
		!record(value) ||
		!Number.isSafeInteger(value.count) ||
		(value.count as number) < 1 ||
		!Number.isSafeInteger(value.sinceUnixMs) ||
		(value.sinceUnixMs as number) < 0
	)
		return undefined;
	const count = value.count as number;
	const senders = parseHeldSenders(value.senders, count);
	return {
		count,
		sinceUnixMs: value.sinceUnixMs as number,
		...(value.openedByEnter === true ? { openedByEnter: true as const } : {}),
		...(senders ? { senders } : {}),
	};
}

/** The name a held message's sender reads as: the app's own name for its
 * Agent, the sender's label in quotes, "answers" for answers to the agent's
 * own questions, or that the sender is unknown. Only the Backend's records
 * name a sender, never a message's text. */
function heldSenderName(
	sender: HmuxHeldPromptSender,
	agentName: (agentId: string) => string | undefined,
): string {
	if (sender.agentId !== undefined)
		return agentName(sender.agentId) ?? t("agents.heldPrompts.unnamedAgent");
	if (sender.label !== undefined)
		return t("agents.heldPrompts.labelSender", { label: sender.label });
	if (sender.decisionAnswer)
		return sender.messages === 1
			? t("agents.heldPrompts.answerSender.one")
			: t("agents.heldPrompts.answerSender.other");
	return t("agents.heldPrompts.unknownSender");
}

/** Who sent the held messages, for the badge's one line: the sender of the
 * most, and how many other senders there are. */
export function heldSendersBadge(
	held: HmuxHeldPrompts,
	agentName: (agentId: string) => string | undefined,
): string | undefined {
	const [first, ...rest] = held.senders ?? [];
	if (!first) return undefined;
	const sender = heldSenderName(first, agentName);
	const others = rest.length + (othersCount(held) > 0 ? 1 : 0);
	return others === 0
		? t("agents.heldPrompts.badgeSender", { sender })
		: t("agents.heldPrompts.badgeSenders", { sender, n: others });
}

/** Who sent the held messages and how many each, for the popover: every
 * named sender, then the rest of the count. */
export function heldSendersLine(
	held: HmuxHeldPrompts,
	agentName: (agentId: string) => string | undefined,
): string | undefined {
	const senders = held.senders ?? [];
	if (senders.length === 0) return undefined;
	const parts = senders.map((sender) =>
		t("agents.heldPrompts.senderCount", {
			sender: heldSenderName(sender, agentName),
			n: sender.messages,
		}),
	);
	const others = othersCount(held);
	if (others > 0)
		parts.push(t("agents.heldPrompts.otherSenders", { n: others }));
	return t("agents.heldPrompts.from", {
		senders: parts.join(t("agents.heldPrompts.senderSeparator")),
	});
}

/** Held messages no named sender accounts for. */
function othersCount(held: HmuxHeldPrompts): number {
	const named = (held.senders ?? []).reduce(
		(sum, sender) => sum + sender.messages,
		0,
	);
	return Math.max(0, held.count - named);
}

/** The prompts a running agent's person holds back with their input, if any. */
export function heldPromptsOf(
	runtime: Pick<HmuxAgentRuntimeState, "lifecycle" | "heldPrompts"> | undefined,
): HmuxHeldPrompts | undefined {
	return runtime?.lifecycle === "running" ? runtime.heldPrompts : undefined;
}

/** The unsent text that holds a running agent's prompts, as the Host counted
 * it, for the person to send or clear. Only the pane's own terminal stream
 * carries it, beside the runtime state: it is the person's text, so it never
 * enters the store, session listings or logs. */
export interface HeldDraft {
	/** Names this exact draft; any change to it is a new revision. */
	readonly revision: bigint;
	/** At most 200 characters, then an ellipsis when the text is longer. */
	readonly preview: string;
}

/** The Host's bound: 200 characters and the ellipsis. */
const MAX_HELD_DRAFT_PREVIEW_CHARS = 201;
const MAX_U64 = 0xffff_ffff_ffff_ffffn;

/** Like the count, presentation from a newer Host never invalidates the
 * record it rides on: anything malformed is simply absent, and with it the
 * Send and Clear actions. */
export function parseHeldDraft(value: unknown): HeldDraft | undefined {
	if (
		!record(value) ||
		typeof value.revision !== "string" ||
		!/^[1-9][0-9]{0,19}$/.test(value.revision) ||
		typeof value.preview !== "string" ||
		value.preview.length === 0 ||
		[...value.preview].length > MAX_HELD_DRAFT_PREVIEW_CHARS
	)
		return undefined;
	const revision = BigInt(value.revision);
	return revision > MAX_U64 ? undefined : { revision, preview: value.preview };
}
