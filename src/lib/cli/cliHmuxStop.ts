import type { AgentCanonicalSpawnV1 } from "@/lib/agents/agentCanonicalSpawn";
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { readAgentRemovalChat } from "@/lib/agents/agentRemovalChat";
import { agentRemovalRegistrationIdentity } from "@/lib/agents/agentRemovalRegistration";
import { CanonicalAgentLegacyWriterRefusedError } from "@/lib/agents/agentWriterPartition";
import type { CanonicalAgentStopReceiptV1 } from "@/lib/agents/canonicalAgentStopLifecycle";
import {
	applyCanonicalAgentStopPresentationV1,
	executeCanonicalAgentStopV1,
	prepareCanonicalAgentStopV1,
} from "@/lib/agents/canonicalAgentStopRuntime";
import { claimCliRequest } from "@/lib/cli/cliRequestBroker";
import {
	resolveAgentByName,
	resolveExactAgent,
} from "@/lib/hmux/identity/hmuxAgentTarget";
import { validSpawnParentClient } from "../../../cli/lib/contracts/spawn-parent.mjs";
import { sameRemovalPreview } from "../../../cli/lib/contracts/agent-removal.mjs";
import type { DureAgentStopCallerV1 } from "@/lib/ipc/dureAgentStop";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import {
	isDureBackendProfileIdV1,
	isDureDomainIdV1,
} from "@/lib/ipc/dureProtocolIdentity";
import { asRecord } from "@/lib/payloadGuards";
import { cleanupExitedManagedAgentRegistration } from "@/lib/sessions/cleanup/exitedManagedAgentCleanupRuntime";
import {
	finalizeManagedAgentRemoval,
	type ManagedAgentStopTarget,
	prepareManagedAgentStopTarget,
	reconcileManagedAgentStop,
	resolveManagedAgentStopTarget,
	stopManagedAgentProvider,
} from "@/lib/sessions/managed/managedAgentStop";
import { resolveLegacyAgentPaneTarget } from "@/lib/sessions/managed/managedAgentTarget";
import {
	type OptionalAgentPaneSelection,
	resolveOptionalAgentPaneSelection,
	revalidateAgentPaneSelection,
} from "@/lib/workspace/pane/agentPaneSelection";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";
import type { Agent } from "@/types";

export interface CliHmuxStopRuntime {
	claim: typeof claimCliRequest;
	resolve: typeof resolveCliHmuxStopTarget;
	prepare: typeof prepareManagedAgentStopTarget;
	reconcile: typeof reconcileManagedAgentStop;
	cleanupExited: typeof cleanupExitedManagedAgentRegistration;
	stop: typeof stopManagedAgentProvider;
	finalize: typeof finalizeManagedAgentRemoval;
	canonical?: {
		prepare: typeof prepareCanonicalAgentStopV1;
		execute: typeof executeCanonicalAgentStopV1;
		finalize: typeof applyCanonicalAgentStopPresentationV1;
	};
}

/** Capture presentation separately from the runtime stop authority. */
export function resolveCliHmuxStopTarget(
	selector: string | { agentId: string; backendProfileId?: string },
	targetPanelId?: string,
): { selection: OptionalAgentPaneSelection } & (
	| { target: ManagedAgentStopTarget }
	| { canonical: Agent & { canonicalSpawn: AgentCanonicalSpawnV1 } }
	| { chat: Agent }
) {
	const agent =
		typeof selector === "string"
			? resolveAgentByName(selector)
			: resolveExactAgent(selector.agentId, selector.backendProfileId);
	const selection: OptionalAgentPaneSelection = targetPanelId
		? resolveOptionalAgentPaneSelection(targetPanelId)
		: { kind: "agent", agentId: agent.id };
	if (selection.kind !== "absent" && selection.agentId !== agent.id) {
		throw new PaneCommandError(
			"pane_changed",
			"selected pane references a different Agent",
		);
	}
	if (agent.canonicalSpawn) {
		return {
			canonical: { ...agent, canonicalSpawn: agent.canonicalSpawn },
			selection,
		};
	}
	if (agent.interactionProfile?.kind === "structured_protocol") {
		return { chat: agent, selection };
	}
	return { target: resolveManagedAgentStopTarget(agent), selection };
}

const canonicalRuntime = {
	prepare: prepareCanonicalAgentStopV1,
	execute: executeCanonicalAgentStopV1,
	finalize: applyCanonicalAgentStopPresentationV1,
};

const runtime: CliHmuxStopRuntime = {
	claim: claimCliRequest,
	resolve: resolveCliHmuxStopTarget,
	prepare: prepareManagedAgentStopTarget,
	reconcile: reconcileManagedAgentStop,
	cleanupExited: cleanupExitedManagedAgentRegistration,
	stop: stopManagedAgentProvider,
	finalize: finalizeManagedAgentRemoval,
	canonical: canonicalRuntime,
};

function agentReceipt(selected: ReturnType<typeof resolveCliHmuxStopTarget>) {
	const { selection } = selected;
	if (!("target" in selected)) {
		const agent = "canonical" in selected ? selected.canonical : selected.chat;
		return {
			id: agent.id,
			name: agent.name,
			sessionId: agent.sessionId,
			...(selection.kind === "agent" ? {} : { panelId: selection.panelId }),
		};
	}
	const { target } = selected;
	return {
		id: target.agent.id,
		name: target.agent.name,
		sessionId: target.binding.sessionId,
		workspaceId: target.binding.workspaceId,
		panelId:
			selection.kind === "agent"
				? resolveLegacyAgentPaneTarget(target.agent).panelId
				: selection.panelId,
	};
}

function stopSelector(params: Record<string, unknown>) {
	const { agentId, backendProfileId } = params;
	if (agentId === undefined) return String(params.name ?? "").trim();
	if (
		!isDureDomainIdV1(agentId) ||
		(backendProfileId !== undefined &&
			!isDureBackendProfileIdV1(backendProfileId)) ||
		params.name !== undefined ||
		(params.targetPanelId !== undefined && backendProfileId === undefined)
	) {
		throw new PaneCommandError(
			"invalid_request",
			"Expected an exact Agent ID and optional backend profile ID.",
		);
	}
	return { agentId, backendProfileId };
}

function parseStopCaller(
	params: Record<string, unknown>,
	routeAuthority: DureBackendRouteAuthorityV1,
): DureAgentStopCallerV1 | undefined {
	if (routeAuthority.target.source === "local") {
		const caller = asRecord(params.caller);
		if (!caller) return undefined;
		if (isDureDomainIdV1(caller.agentId)) {
			return { caller: { agentId: caller.agentId } };
		}
		const session = asRecord(caller.session);
		if (
			session &&
			isDureDomainIdV1(session.sessionId) &&
			isDureDomainIdV1(session.workspaceId)
		) {
			return {
				caller: {
					session: {
						sessionId: session.sessionId,
						workspaceId: session.workspaceId,
					},
				},
			};
		}
		return undefined;
	}
	if (validSpawnParentClient(params.callerClient)) {
		return {
			callerClient: {
				clientId: params.callerClient.clientId,
				agentId: params.callerClient.agentId,
			},
		};
	}
	return undefined;
}

export async function handleCliHmuxStop(
	params: Record<string, unknown>,
	reqId: string,
	deps: CliHmuxStopRuntime = runtime,
	action: "hmux.stop" | "hmux.stop.preview" = "hmux.stop",
) {
	let claimed = false;
	const claim = async () => {
		if (claimed) return true;
		claimed = await deps.claim(reqId);
		return claimed;
	};
	let selected: ReturnType<typeof resolveCliHmuxStopTarget> | undefined;
	let stopped: Awaited<ReturnType<typeof stopManagedAgentProvider>> | undefined;
	let cleanup: Awaited<
		ReturnType<typeof cleanupExitedManagedAgentRegistration>
	>;
	let dispatchStop: CanonicalAgentStopReceiptV1 | undefined;
	try {
		const selector = stopSelector(params);
		const targetPanelId =
			String(params.targetPanelId ?? "").trim() || undefined;
		selected = deps.resolve(selector, targetPanelId);
		const { selection } = selected;
		if (!(await claim())) return null;
		const agent = "target" in selected ? selected.target.agent
			: "canonical" in selected ? selected.canonical : selected.chat;
		const chat = await readAgentRemovalChat(agent);
		const unsent = chat ? { queued: chat.queued, draft: chat.draft } : undefined;
		const preview = {
			source: "app",
			agentId: agent.id,
			sessionId: agent.sessionId,
			operationId: agent.canonicalSpawn?.operationId,
			backendProfileId: agent.canonicalSpawn?.backendProfileId ?? agentManagerBackendProfileId(agent),
			interactionSessionId: agent.interactionProfile?.kind === "structured_protocol"
				? agent.interactionProfile.interactionSessionId : undefined,
			...unsent,
		};
		if (action === "hmux.stop.preview") {
			return { ok: true, preview, unsent, agent: agentReceipt(selected) };
		}
		if (params.expected !== undefined && !sameRemovalPreview(params.expected, preview)) {
			throw new PaneCommandError("pane_changed", "The Agent or its unsent messages changed. Confirm removal again.");
		}
		if ("chat" in selected) {
			const { prepareAgentRemoval, executeAgentRemoval } = await import("@/lib/agents/resourceLifecycle");
			const operation = await prepareAgentRemoval(agent.id, {
				deleteWorktree: false,
				expectedIdentity: agentRemovalRegistrationIdentity(agent),
			});
			if (operation.preview.agents.length !== 1 || operation.preview.agents[0].id !== agent.id) {
				throw new PaneCommandError("pane_changed", "The selected Chat changed.");
			}
			revalidateAgentPaneSelection(selection);
			const removed = await executeAgentRemoval(operation, {
				stopCaller: (authority) => parseStopCaller(params, authority),
			});
			return { ok: true, removed, unsent, agent: agentReceipt(selected) };
		}
		if ("canonical" in selected) {
			const canonical = deps.canonical ?? canonicalRuntime;
			revalidateAgentPaneSelection(selection);
			const prepared = await canonical.prepare(selected.canonical);
			const stopCaller = parseStopCaller(params, prepared.routeAuthority);
			revalidateAgentPaneSelection(selection);
			dispatchStop = await canonical.execute({
				...prepared,
				client: {
					...prepared.client,
					apply: (receipt, authority) => {
						revalidateAgentPaneSelection(selection);
						if (receipt.workspaceDisposition !== "preserve") {
							throw new Error(
								"An existing stop removes the workspace; resume it through its original cleanup flow",
							);
						}
						return stopCaller
							? prepared.client.apply(receipt, authority, stopCaller)
							: prepared.client.apply(receipt, authority);
					},
				},
			});
			if (!(await canonical.finalize(prepared.provenance, dispatchStop))) {
				throw new Error(
					"Agent presentation changed; retry cleanup for the original Agent",
				);
			}
			return { ok: true, dispatchStop, unsent, agent: agentReceipt(selected) };
		}
		const target = await deps.prepare(selected.target);
		selected = { target, selection };

		stopped = await deps.reconcile(target);
		if (!stopped) {
			cleanup = await deps.cleanupExited(target.agent);
			if (cleanup) {
				if (
					cleanup.outcome !== "cleaned" &&
					cleanup.reason !== "already_removed"
				) {
					throw new Error(
						cleanup.message ??
							`exited managed agent cleanup refused: ${cleanup.reason ?? "unknown"}`,
					);
				}
				return { ok: true, cleanup, unsent, agent: agentReceipt(selected) };
			}
			revalidateAgentPaneSelection(selection);
			stopped = await deps.stop(target);
		}
		await deps.finalize(stopped.target, stopped.receipt);
		return { ok: true, stop: stopped.receipt, unsent, agent: agentReceipt(selected) };
	} catch (error) {
		if (!(await claim())) return null;
		return {
			ok: false,
			error: {
				code:
					error instanceof CanonicalAgentLegacyWriterRefusedError
						? error.code
						: error instanceof PaneCommandError
							? error.code
							: selected && "canonical" in selected
								? dispatchStop
									? "agent_dispatch_stop_cleanup_failed"
									: "agent_dispatch_stop_failed"
								: stopped || cleanup
									? "managed_agent_cleanup_failed"
									: "hmux_managed_stop_failed",
				message:
					stopped || dispatchStop
						? `${error instanceof Error ? error.message : String(error)}; provider is stopped and the same command can safely retry registry cleanup`
						: error instanceof Error
							? error.message
							: String(error),
			},
			...(stopped ? { stop: stopped.receipt } : {}),
			...(cleanup ? { cleanup } : {}),
			...(dispatchStop ? { dispatchStop } : {}),
			...(selected ? { agent: agentReceipt(selected) } : {}),
		};
	}
}
