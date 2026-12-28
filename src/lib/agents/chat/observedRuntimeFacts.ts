import type { AgentTimelinePageV1 } from "@/lib/agents/chat/agentConversationContract";
import { sessionHeldUntil } from "@/lib/agents/chat/lifecycleRowPresentation";
import type { ObservedProviderModelV1 } from "@/lib/agents/providerModels";
import { parseProviderModels } from "@/lib/agents/providerModels";
import { cloudContactLost, observedProviderExit as readProviderExit } from "../../../../cli/lib/contracts/agent-session-exit.mjs";
import { remoteCloudSession } from "../../../../cli/lib/contracts/remote-cloud.mjs";
import { summarizedPrompt } from "../../../../cli/lib/contracts/conversation-summary.mjs";

export interface ObservedSessionInit {
	readonly model: string | null;
	readonly permissionMode: string | null;
}

const EMPTY: ObservedSessionInit = { model: null, permissionMode: null };

/** A session_ready after a lost connection only makes the client available
 * again. Read back across process restarts to the latest turn boundary. */
function latestTurnBoundary(page: AgentTimelinePageV1) {
	for (let at = page.rows.length - 1; at >= 0; at--) {
		const { body } = page.rows[at].item;
		if (body.type === "message" && body.role === "user") return "prompt";
		if (body.type !== "lifecycle") continue;
		if (cloudContactLost(body)) return "contact_lost";
		if (body.state.startsWith("turn_")) return body.state;
	}
}

/** An exit can end the local client while the cloud turn still runs. The
 * phone hub reads the same (`cloud_turn_unconfirmed` in
 * `agent_conversation_outcome.rs`), held with this to
 * `cloud-turn-unconfirmed-v1.json`. */
export function observedCloudTurnUnconfirmed(page: AgentTimelinePageV1): boolean {
	return (page.place?.kind === "cloud" && !!page.activeTurn) ||
		remoteCloudSession(page.place, page)?.status === "unconfirmed" ||
		latestTurnBoundary(page) === "contact_lost";
}

/** A tool can outlive its turn. As in the transcript, each call's latest
 * snapshot wins, including a result that arrived in a later turn. */
function hasRunningTool(page: AgentTimelinePageV1): boolean {
	const running = new Set<string>();
	for (const { item: { body } } of page.rows) {
		if (body.type !== "tool") continue;
		if (body.state === "running") running.add(body.toolCallId);
		else running.delete(body.toolCallId);
	}
	return running.size > 0;
}

/** A completion counter can still name an earlier success after a cut-off
 * turn. A running tool leaves the answer open: it can finish without a
 * change in the activity feed, so the list can check again later. A page
 * that holds no turn's start or end says nothing either way. A turn that was
 * stopped has no answer to wait for: "stopped", with nothing else open. */
export function observedTurnCompleted(page: AgentTimelinePageV1): boolean | "stopped" | undefined {
	if (page.activeTurn || page.latestFailure || page.pendingRequests.length ||
		page.queuedInputs?.inputs.length || page.goal?.status === "active") return false;
	const remote = remoteCloudSession(page.place, page);
	if (remote && remote.status !== "result" && remote.status !== "canceled") return false;
	const boundary = latestTurnBoundary(page);
	if (boundary === "turn_canceled") return "stopped";
	if (boundary !== "turn_completed") return boundary && false;
	return hasRunningTool(page) ? undefined : true;
}

/** Shared sidebar activity from durable rows and the current live projection.
 * Loading an older page cannot make the latest observed activity go backwards.
 * The text is the last prompt that asked for work: a `/compact`, which a
 * summary stands for, is none. */
export function observedConversationActivity(page: AgentTimelinePageV1): {
	text: string;
	at: number | undefined;
} {
	let text = "";
	let at: number | undefined;
	const summarized = summarizedPrompt(page.rows);
	for (const row of page.rows) {
		const body = row.item.body;
		if (
			body.type === "provider_evidence" ||
			body.type === "history_boundary" ||
			(body.type === "lifecycle" && !body.state.startsWith("turn_"))
		)
			continue;
		at = Math.max(at ?? 0, row.item.createdAtMs);
		if (
			row.item.body.type === "message" &&
			row.item.body.role === "user" &&
			!summarized(row.item)
		) {
			text = row.item.body.markdown;
		}
	}
	for (const live of page.liveText) at = Math.max(at ?? 0, live.updatedAtMs);
	for (const pending of page.pendingRequests) {
		at = Math.max(at ?? 0, pending.request.createdAtMs);
	}
	return { text, at };
}

/** The provider process behind a conversation has ended: the newest session
 * lifecycle row on the page is its exit. */
export interface ObservedProviderExit {
	/** The exit row, so an ended episode has one identity. */
	readonly itemId: string;
	/** How it ended (`exit 143`), or null for a clean exit. */
	readonly reason: string | null;
	/** Until when its backend starts nothing for it, when it holds it
	 * (`sessionHeldUntil`). */
	readonly heldUntilMs?: number;
}

/** The shared exit observation with this client's backend restart hold. */
export function observedProviderExit(
	page: Pick<AgentTimelinePageV1, "rows"> | undefined,
): ObservedProviderExit | undefined {
	const exit = readProviderExit(page);
	if (!exit) return undefined;
	const createdAtMs = page?.rows.find((row) => row.item.itemId === exit.itemId)
		?.item.createdAtMs;
	const heldUntilMs =
		createdAtMs === undefined
			? undefined
			: sessionHeldUntil(exit.reason, createdAtMs);
	return { ...exit, ...(heldUntilMs !== undefined && { heldUntilMs }) };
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
			model:
				typeof value.model === "string" && value.model ? value.model : null,
			permissionMode:
				typeof value.permissionMode === "string" && value.permissionMode
					? value.permissionMode
					: null,
		};
	}
	return EMPTY;
}

/** A model and effort a Chat's runtime reports (#2718). */
interface TurnSettingsValues {
	readonly model: string | null;
	readonly effort: string | null;
}

/** When a runtime applies an in-place pick: on the next turn (Codex), or on
 * its next model call including mid-turn (Claude). */
export type TurnSettingsScope = "next_turn" | "in_session";

/** What a Chat's runtime reports of its model and effort (#2718): what it
 * runs, null where the page holds no report of it, and the newest turn that
 * started with values it had not said it runs, with whether a report of what
 * it ran came after it. */
export interface ObservedTurnSettings extends TurnSettingsValues {
	readonly started?: TurnSettingsValues & { readonly ended: boolean };
	readonly scope?: TurnSettingsScope;
}

/** What a Chat's runtime says of its model and effort: a Codex thread's, as
 * its thread started or resumed and as its rollout recorded each turn; a
 * Claude Chat's, as its Query initialized and as its transcript recorded each
 * completed turn; and the values each turn started with that it hadn't said it
 * runs. Only a runtime that takes a pick of its model and effort without a
 * restart reports them. The newest reports win, of the session the page shows
 * last: null when that session began or ended after them, or for a runtime
 * that reports none; undefined when the page holds neither reports nor a
 * session's start or end, which a turn longer than the page pushes out. */
export function observedTurnSettings(
	page: Pick<AgentTimelinePageV1, "rows"> | undefined,
): ObservedTurnSettings | null | undefined {
	if (!page) return undefined;
	let ran: TurnSettingsValues | undefined;
	let started: ObservedTurnSettings["started"];
	let scope: TurnSettingsScope | undefined;
	let turnAborted = false;
	let bounded = false;
	for (let index = page.rows.length - 1; index >= 0; index -= 1) {
		const body = page.rows[index]?.item.body;
		if (body?.type === "lifecycle") {
			if (body.state === "session_ready" || body.state === "session_exited") {
				bounded = true;
				break;
			}
			if (
				ran === undefined &&
				(body.state === "turn_completed" ||
					body.state === "turn_failed" ||
					body.state === "turn_canceled")
			) {
				turnAborted = true;
			}
			continue;
		}
		if (
			body?.type !== "provider_evidence" ||
			body.kind !== "turn_settings" ||
			typeof body.value !== "object" ||
			body.value === null
		) {
			continue;
		}
		const { phase, model, effort, scope: rawScope } = body.value as Record<
			string,
			unknown
		>;
		const values = {
			model: typeof model === "string" && model ? model : null,
			effort: typeof effort === "string" && effort ? effort : null,
		};
		const parsedScope: TurnSettingsScope | undefined =
			rawScope === "in_session" ? "in_session" : undefined;
		if (phase === "ran") {
			ran ??= values;
			scope ??= parsedScope;
		} else if (phase === "started") {
			if (!turnAborted) {
				started ??= { ...values, ended: ran !== undefined };
			}
			scope ??= parsedScope;
		}
		if (ran && (started || turnAborted)) break;
	}
	if (!ran && !started) return bounded ? null : undefined;
	return {
		model: ran?.model ?? null,
		effort: ran?.effort ?? null,
		...(started ? { started } : {}),
		...(scope === "in_session" ? { scope } : {}),
	};
}

/** The provider-reported conversation title (codex thread name; a Claude
 * session summary later). A description, never an identity — the agent name
 * stays the only user-renamable label. Newest evidence wins. */
export function observedConversationTitle(
	page: Pick<AgentTimelinePageV1, "rows"> | undefined,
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
	namespace?: string,
): readonly ObservedProviderModelV1[] | null {
	if (!page) return null;
	for (let index = page.rows.length - 1; index >= 0; index -= 1) {
		const body = page.rows[index]?.item.body;
		if (
			!body ||
			body.type !== "provider_evidence" ||
			body.kind !== "provider_catalog" ||
			(namespace !== undefined && body.namespace !== namespace) ||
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
			if (
				typeof value.name !== "string" ||
				!PROVIDER_COMMAND_NAME.test(value.name)
			) {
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
									typeof alias === "string" &&
									PROVIDER_COMMAND_NAME.test(alias),
							)
						: [],
				},
			];
		});
	}
	return null;
}
