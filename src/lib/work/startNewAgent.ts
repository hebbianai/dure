import {
	createAgentStartClient,
	type AgentStartRequestV1,
} from "@/lib/ipc/dureAgentStart";
import { createPromptAttachmentSave } from "@/lib/agents/promptAttachmentSave";
import { resolveAgentRuntimeCredentialPreparation } from "@/lib/agents/agentRuntimeCredentialSwitch";
import { resolveProjectBackend } from "@/lib/agents/projectBackend";
import { saveQuickDispatchAttachments } from "@/lib/ipc";
import { saveSessionFiles } from "@/lib/files/sessionFileTransfer";
import {
	assertDureBackendRouteAuthority,
	dureBackendCapabilityMissing,
	dureBackendRefused,
} from "@/lib/ipc/dureBackend";
import {
	invalidRunReceipt,
	DureAgentRunError,
	parseReceiptLifecycle,
	stageFailed,
	agentRunTransportError,
} from "@/lib/ipc/dureAgentRun";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { isDureDomainIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import { asRecord } from "@/lib/payloadGuards";
import { t } from "@/lib/i18n";
import type { TeamDraftFile } from "@/lib/team/teamModel";
import type { NewAgentChoices } from "./newAgentDraft";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { useStore } from "@/store";

export interface StartNewAgentRequest extends NewAgentChoices {
	requestId: string;
	body: string;
	files: readonly TeamDraftFile[];
}
export interface StartedNewAgent {
	requestId: string;
	agentId: string;
	name: string;
	profile: string;
	conversation: string;
	seq: number;
	place: string;
}
export type StartNewAgent = (
	request: StartNewAgentRequest,
) => Promise<StartedNewAgent>;
export class NewAgentNotStarted extends Error {
	constructor(readonly cause: unknown) {
		super(cause instanceof Error ? cause.message : String(cause));
	}
}
interface PreparedStart {
	route: DureBackendRouteAuthorityV1;
	body: AgentStartRequestV1;
}
// An unanswered start retains its exact route, credential and saved files.
const savedFiles = new Map<
	string,
	ReturnType<typeof createPromptAttachmentSave>
>();
const prepared = new Map<string, PreparedStart>();

async function prepare(request: StartNewAgentRequest): Promise<PreparedStart> {
	const state = useStore.getState();
	const route = await resolveProjectBackend(
		request.hostId
			? { kind: "ssh", sshHostId: request.hostId }
			: { kind: "local" },
	);
	if (!route) throw new Error(t("work.new.backendRequired"));
	const project = state.projects.find(
		(project) => project.id === request.projectId,
	);
	if (request.projectId && !project)
		throw new Error(t("agents.quickDispatch.projectGone"));
	const credential = resolveAgentRuntimeCredentialPreparation({
		provider: request.provider,
		backendProfileId: route.profileId,
		routeAuthority: route,
		action: { targetCredentialId: request.accountId },
		agent: undefined,
		accounts: state.accounts,
	});
	const executionProfile = await credential({
		routeAuthority: route,
		checkpoint: () => {},
		assertRouteAuthority: async () => {
			await assertDureBackendRouteAuthority(route);
		},
	});
	const files = request.files.map((file) => {
		if (file.dataB64 === undefined)
			throw new Error(t("agents.chat.attachmentUnavailable"));
		return { fileName: file.fileName, dataB64: file.dataB64 };
	});
	const save =
		savedFiles.get(request.requestId) ?? createPromptAttachmentSave();
	savedFiles.set(request.requestId, save);
	const attachments = await save.save(JSON.stringify(route), files, (files) =>
		request.hostId
			? saveSessionFiles(request.hostId, files)
			: saveQuickDispatchAttachments(request.requestId, files),
	);
	return {
		route,
		body: {
			schemaVersion: 1,
			idempotencyKey: request.requestId,
			note: request.body,
			attachments,
			place: request.folderPath
				? { kind: "folder", path: request.folderPath }
				: project
					? { kind: "folder", path: project.path }
					: { kind: "no_project" },
			...(request.useWorktree === false
				? { worktree: { kind: "project_root" } }
				: {}),
			...(request.name?.trim() ? { name: request.name.trim() } : {}),
			providerId: request.provider,
			executionProfile,
			...(request.model ? { model: request.model } : {}),
			...(request.effort ? { effort: request.effort } : {}),
			...(request.permission === "inherit"
				? {}
				: { permissionOverride: request.permission }),
			...(request.reportsTo
				? { parentClaim: { agentId: request.reportsTo } }
				: {}),
		},
	};
}

/** The same backend operation as dure run. Its transport gates the capability;
 * no client fallback may create another agent after an uncertain response. */
export const startNewAgent: StartNewAgent = async (request) => {
	let start = prepared.get(request.requestId);
	if (!start) {
		try {
			start = await prepare(request);
			prepared.set(request.requestId, start);
		} catch (cause) {
			throw new NewAgentNotStarted(cause);
		}
	}
	const call = await createAgentStartClient()
		.start(start.body, start.route)
		.catch((cause: unknown) => {
			if (
				dureBackendCapabilityMissing(cause, "agent_spawn.start.v1") ||
				dureBackendRefused(cause, "backend_transport_operation_not_listed")
			) {
				prepared.delete(request.requestId);
				throw new NewAgentNotStarted(new Error(t("work.new.backendRequired")));
			}
			throw agentRunTransportError(cause);
		});
	const receipt = asRecord(call.result.receipt);
	const plan = asRecord(receipt?.plan);
	const planned = asRecord(plan?.request);
	const conversation = asRecord(call.result.conversation);
	const place = asRecord(call.result.place);
	const recovery = asRecord(receipt?.recovery);
	const lifecycle =
		recovery &&
		parseReceiptLifecycle(receipt?.state, recovery, receipt?.terminalCode);
	const authority = asRecord(plan?.authority);
	if (
		call.result.schemaVersion !== 1 ||
		receipt?.schemaVersion !== 1 ||
		!lifecycle ||
		authority?.backendId !== call.backend.id ||
		authority?.backendGeneration !== call.backend.generation ||
		!isDureDomainIdV1(plan?.agentId) ||
		typeof planned?.agentName !== "string" ||
		!planned.agentName.trim()
	) {
		throw invalidRunReceipt();
	}
	if (lifecycle.state !== "succeeded") {
		const details = {
			idempotencyKey: request.requestId,
			operationId: receipt.operationId,
			state: lifecycle.state,
			recovery: lifecycle.recovery,
		};
		if (lifecycle.state === "retry_required") {
			throw stageFailed(
				lifecycle.recovery.stage,
				lifecycle.recovery.errorCode,
				lifecycle.recovery.detail,
				details,
			);
		}
		throw new DureAgentRunError(
			lifecycle.recovery.errorCode ??
				lifecycle.terminalCode ??
				"agent_run_start_pending",
			lifecycle.state === "prompt_delivery_uncertain"
				? t("ipc.dureRun.promptUncertain", {
						code:
							lifecycle.recovery.errorCode ?? "agent_spawn_prompt_uncertain",
					})
				: t("work.new.startPending"),
			details,
		);
	}
	if (
		typeof conversation?.conversation !== "string" ||
		!conversation.conversation ||
		!Number.isSafeInteger(conversation.seq) ||
		Number(conversation.seq) < 1 ||
		typeof place?.path !== "string" ||
		(place.kind !== "project" && place.kind !== "no_project")
	)
		throw invalidRunReceipt();
	const opened = await directConversations().openWith(
		start.route.profileId,
		plan.agentId,
	);
	if ("refused" in opened || opened.conversation !== conversation.conversation)
		throw new Error(t("work.conversation.reading"));
	prepared.delete(request.requestId);
	savedFiles.delete(request.requestId);
	return {
		requestId: request.requestId,
		agentId: plan.agentId,
		name: planned.agentName,
		profile: start.route.profileId,
		conversation: conversation.conversation,
		seq: Number(conversation.seq),
		place: place.path,
	};
};

/** A read on the chosen backend; naming has no client rule or launch side effect. */
export async function suggestNewAgentName(
	note: string,
	hostId: string | null,
): Promise<string> {
	const route = await resolveProjectBackend(
		hostId ? { kind: "ssh", sshHostId: hostId } : { kind: "local" },
	);
	if (!route) throw new Error(t("work.new.backendRequired"));
	return createAgentStartClient().suggestName(note, route);
}
