import type {
	HmuxAgentRuntimeState,
	HmuxHeldPrompts,
} from "@/lib/ipc/hmuxContracts";

const record = (value: unknown): value is Record<string, unknown> =>
	typeof value === "object" && value !== null && !Array.isArray(value);

/** Optional presentation from newer Hosts must never invalidate the Host's
 * semantic state: anything malformed is simply absent. */
export function parseHeldPrompts(value: unknown): HmuxHeldPrompts | undefined {
	if (
		!record(value) ||
		!Number.isSafeInteger(value.count) ||
		(value.count as number) < 1 ||
		!Number.isSafeInteger(value.sinceUnixMs) ||
		(value.sinceUnixMs as number) < 0
	)
		return undefined;
	return {
		count: value.count as number,
		sinceUnixMs: value.sinceUnixMs as number,
	};
}

/** The prompts a running agent's unsent input holds back, if any. */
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
