import type { AgentTimelinePageV1 } from "@/lib/agents/chat/agentConversationContract";
import type { ObservedProviderModelV1 } from "@/lib/agents/providerModels";
import { parseProviderModels } from "@/lib/agents/providerModels";
import { sessionExitReason } from "../../../../cli/lib/contracts/agent-session-exit.mjs";
import { summarizedPrompt } from "../../../../cli/lib/contracts/conversation-summary.mjs";

export interface ObservedSessionInit {
	readonly model: string | null;
	readonly permissionMode: string | null;
}

const EMPTY: ObservedSessionInit = { model: null, permissionMode: null };

/** How far a running turn's activity time may trail its newest word. Every
 * agent row, their order and the phone's list are derived from this time, so
 * each step it takes derives them all again; they show it in minutes. */
const RUNNING_ACTIVITY_STEP_MS = 15_000;

/** Shared sidebar activity from durable rows and the current live projection.
 * Loading an older page cannot make the latest observed activity go backwards.
 * The text is the last prompt that asked for work: a `/compact`, which a
 * summary stands for, is none. While a turn runs its time moves in steps from
 * the person's latest message, which is told at once, as the turn's end is. */
export function observedConversationActivity(page: AgentTimelinePageV1): {
	text: string;
	at: number | undefined;
} {
	let text = "";
	let at: number | undefined;
	let messagedAt = 0;
	const summarized = summarizedPrompt(page.rows);
	for (const row of page.rows) {
		const body = row.item.body;
		if (
			body.type === "provider_evidence" || body.type === "history_boundary" ||
			(body.type === "lifecycle" && !body.state.startsWith("turn_"))
		) continue;
		at = Math.max(at ?? 0, row.item.createdAtMs);
		if (
			row.item.body.type === "message" &&
			row.item.body.role === "user"
		) {
			messagedAt = Math.max(messagedAt, row.item.createdAtMs);
			if (!summarized(row.item)) text = row.item.body.markdown;
		}
	}
	for (const live of page.liveText) at = Math.max(at ?? 0, live.updatedAtMs);
	for (const pending of page.pendingRequests) {
		at = Math.max(at ?? 0, pending.request.createdAtMs);
	}
	if (page.activeTurn && at !== undefined)
		at -= (at - messagedAt) % RUNNING_ACTIVITY_STEP_MS;
	return { text, at };
}

/** The provider process behind a conversation has ended: the newest session
 * lifecycle row on the page is its exit. */
export interface ObservedProviderExit {
	/** The exit row, so an ended episode has one identity. */
	readonly itemId: string;
	/** How it ended (`exit 143`), or null for a clean exit. */
	readonly reason: string | null;
}

/** Whether the provider behind this conversation has exited, read from the
 * timeline the conversation already shows: of its `session_ready` and
 * `session_exited` rows, the newest is the exit. A relaunched provider writes
 * `session_ready` after it, which ends the episode. Undefined while the page
 * holds neither. */
export function observedProviderExit(
	page: Pick<AgentTimelinePageV1, "rows"> | undefined,
): ObservedProviderExit | undefined {
	if (!page) return undefined;
	for (let index = page.rows.length - 1; index >= 0; index -= 1) {
		const item = page.rows[index]?.item;
		const body = item?.body;
		if (
			!item ||
			body?.type !== "lifecycle" ||
			(body.state !== "session_ready" && body.state !== "session_exited")
		)
			continue;
		return body.state === "session_exited"
			? { itemId: item.itemId, reason: sessionExitReason(body.detail) }
			: undefined;
	}
	return undefined;
}

/** What the running provider session reported about itself at initialization
 * (Claude's `system:init` travels as durable provider evidence). This is the
 * honest answer to "which model is the CLI default actually using" — an
 * observation, shown only when the provider reported it, never guessed. */
export function observedSessionInit(
	page: Pick<AgentTimelinePageV1, "rows"> | undefined,
): ObservedSessionInit {
	if (!page) return EMPTY;
	for (let index = page.rows.length - 1; index >= 0; index -= 1) {
		const body = page.rows[index]?.item.body;
		if (
			!body ||
			body.type !== "provider_evidence" ||
			body.kind !== "provider_session_initialized" ||
			typeof body.value !== "object" ||
			body.value === null
		) {
			continue;
		}
		const value = body.value as Record<string, unknown>;
		return {
			model: typeof value.model === "string" && value.model ? value.model : null,
			permissionMode:
				typeof value.permissionMode === "string" && value.permissionMode
					? value.permissionMode
					: null,
		};
	}
	return EMPTY;
}

/** The provider-reported conversation title (codex thread name; a Claude
 * session summary later). A description, never an identity — the agent name
 * stays the only user-renamable label. Newest evidence wins. */
export function observedConversationTitle(
	page: AgentTimelinePageV1 | undefined,
): string | null {
	if (!page) return null;
	for (let index = page.rows.length - 1; index >= 0; index -= 1) {
		const body = page.rows[index]?.item.body;
		if (
			!body ||
			body.type !== "provider_evidence" ||
			body.kind !== "conversation_title" ||
			typeof body.value !== "object" ||
			body.value === null
		) {
			continue;
		}
		const title = (body.value as Record<string, unknown>).title;
		if (typeof title !== "string") return null;
		const trimmed = title.trim();
		return trimmed.length > 0 ? trimmed : null;
	}
	return null;
}

/** The running provider's own model/effort catalog, published once per
 * session init as durable evidence. Null until (or unless) the provider
 * reported one. An explicit empty report clears previous choices. */
export function observedProviderCatalog(
	page: Pick<AgentTimelinePageV1, "rows"> | undefined,
): readonly ObservedProviderModelV1[] | null {
	if (!page) return null;
	for (let index = page.rows.length - 1; index >= 0; index -= 1) {
		const body = page.rows[index]?.item.body;
		if (
			!body ||
			body.type !== "provider_evidence" ||
			body.kind !== "provider_catalog" ||
			typeof body.value !== "object" ||
			body.value === null
		) {
			continue;
		}
		const models = (body.value as Record<string, unknown>).models;
		if (!Array.isArray(models)) return null;
		return parseProviderModels(models);
	}
	return null;
}

export interface ObservedProviderCommandV1 {
	readonly name: string;
	readonly description: string | null;
	readonly argumentHint: string | null;
	readonly aliases: readonly string[];
}

const PROVIDER_COMMAND_NAME = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,63}$/u;

/** The slash commands the running provider session reported it can run
 * (Claude's `supportedCommands()`, refreshed on `commands_changed`). Null
 * until — or unless — the provider reported a list; newest evidence wins. */
export function observedProviderCommands(
	page: Pick<AgentTimelinePageV1, "rows"> | undefined,
): readonly ObservedProviderCommandV1[] | null {
	if (!page) return null;
	for (let index = page.rows.length - 1; index >= 0; index -= 1) {
		const body = page.rows[index]?.item.body;
		if (
			!body ||
			body.type !== "provider_evidence" ||
			body.kind !== "provider_commands" ||
			typeof body.value !== "object" ||
			body.value === null
		) {
			continue;
		}
		const commands = (body.value as Record<string, unknown>).commands;
		if (!Array.isArray(commands)) return null;
		return commands.flatMap((entry): ObservedProviderCommandV1[] => {
			if (typeof entry !== "object" || entry === null) return [];
			const value = entry as Record<string, unknown>;
			if (typeof value.name !== "string" || !PROVIDER_COMMAND_NAME.test(value.name)) {
				return [];
			}
			return [
				{
					name: value.name,
					description:
						typeof value.description === "string" && value.description
							? value.description
							: null,
					argumentHint:
						typeof value.argumentHint === "string" && value.argumentHint
							? value.argumentHint
							: null,
					aliases: Array.isArray(value.aliases)
						? value.aliases.filter(
								(alias): alias is string =>
									typeof alias === "string" && PROVIDER_COMMAND_NAME.test(alias),
							)
						: [],
				},
			];
		});
	}
	return null;
}
