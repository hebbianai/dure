import {
	validLevelRequest,
	readLevelSelection,
	type WorkLevelRequest,
} from "../../../cli/lib/contracts/work-level-launch.mjs";
import { validAutomaticSelection, isProviderEffortSelection } from "../../../cli/lib/contracts/provider-launch-selection.mjs";
import { validProviderNotice } from "../../../cli/lib/contracts/launch-provider.mjs";
import { parseAgentExecutionProfileV1, type AgentExecutionProfileV1 } from "@/lib/agents/chat/agentConversationContract";
import {
	createRunRequester,
	type DureAgentRunPermissionOverrideV1,
	invalidRunReceipt,
} from "./dureAgentRun";
import {
	type DureBackendInvoke,
	dureBackendCapabilityMissing,
} from "./dureBackend";
import { PROJECT_ACCOUNTS_CAPABILITY } from "./dureProjectAccounts";
import type { DureBackendRouteAuthorityV1 } from "./dureBackendRoute";

export interface AgentStartRequestV1 extends Record<string, unknown> {
	schemaVersion: 1;
	idempotencyKey: string;
	note: string;
	confirmedPromptDigest?: string;
	attachments?: readonly string[];
	place:
		| { kind: "project"; projectId: string }
		| { kind: "folder"; path: string }
		| { kind: "no_project" };
	providerId: string;
	workLevel?: WorkLevelRequest;
	executionProfile?: AgentExecutionProfileV1;
	name?: string;
}

export interface WorkLevelQuestion {
	workLevel: WorkLevelRequest;
	permissionOverride: DureAgentRunPermissionOverrideV1;
	effort?: string;
	projectId?: string;
	interactionPreference?: "native_cli";
}

/** The shared New operation, on an exact route. The native operation catalog
 * requires agent_spawn.start.v1 for both calls. No preview/apply fallback or
 * automatic retry: the caller retains the request when its answer is unknown. */
export function createAgentStartClient(invokeCommand?: DureBackendInvoke) {
	const request = createRunRequester(invokeCommand);
	return {
		status(idempotencyKey: string, authority: DureBackendRouteAuthorityV1) {
			return request(
				"agent_spawn.status",
				{ schemaVersion: 1, idempotencyKey, includeStart: true },
				{ kind: "exact", authority },
			);
		},
		start(body: AgentStartRequestV1, authority: DureBackendRouteAuthorityV1) {
			return request("agent_spawn.start", body, { kind: "exact", authority },
				body.confirmedPromptDigest ? "person" : undefined);
		},
		/** A person's new conversation has no setup command. Only ask for
		 * a suggestion, without sending a note or reserving a login. Sends
		 * `projectId` only when the backend declares `project_accounts.v1`
		 * (falling back without it on older backends). */
		async suggestProvider(
			permissionOverride: DureAgentRunPermissionOverrideV1,
			authority: DureBackendRouteAuthorityV1,
			projectId?: string,
			interactionPreference?: "native_cli",
		) {
			const base = {
				schemaVersion: 1,
				permissionOverride,
				hasSetupCommand: false,
				...(interactionPreference ? { interactionPreference } : {}),
			};
			const read = (project?: string) => request(
				"agent_spawn.suggest_provider",
				project ? { ...base, projectId: project } : base,
				{ kind: "exact", authority },
			);
			const { result } = await read(projectId).catch((error) => {
				if (!projectId || !dureBackendCapabilityMissing(error, PROJECT_ACCOUNTS_CAPABILITY)) throw error;
				return read();
			});
			const profile = parseAgentExecutionProfileV1(result.executionProfile);
			if (result.schemaVersion !== 1 || !profile ||
				(profile.kind === "credential_reference" && !profile.credential_generation) ||
				!validAutomaticSelection(result.providerId, profile, result.model) || !validProviderNotice(result.providerNotice))
				throw invalidRunReceipt();
			return { provider: result.providerId, notice: result.providerNotice, profile };
		},
		/** A project or login pin must never disappear on an older host. */
		async suggestWorkLevel(
			question: WorkLevelQuestion,
			authority: DureBackendRouteAuthorityV1,
		) {
			const { workLevel, effort, projectId, interactionPreference, permissionOverride } = question;
			if (!validLevelRequest(workLevel) || (effort !== undefined && !isProviderEffortSelection(effort)))
				throw invalidRunReceipt();
			const { result } = await request(
				"agent_spawn.suggest_provider",
				{
					schemaVersion: 1,
					providerId: "auto",
					permissionOverride,
					hasSetupCommand: false,
					workLevel,
					...(effort === undefined ? {} : { effort }),
					...(projectId === undefined ? {} : { projectId }),
					...(interactionPreference === undefined ? {} : { interactionPreference }),
				},
				{ kind: "exact", authority },
			);
			const profile = parseAgentExecutionProfileV1(result.executionProfile);
			const selection = readLevelSelection(question, result, result.providerNotice);
			if (result.schemaVersion !== 1 || !profile || !selection ||
				result.levelRevision !== selection.levelRevision) throw invalidRunReceipt();
			return { ...selection, profile };
		},
		async suggestName(
			note: string,
			authority: DureBackendRouteAuthorityV1,
		): Promise<string> {
			const call = await request(
				"agent_spawn.suggest_name",
				{ schemaVersion: 1, note },
				{ kind: "exact", authority },
			);
			if (
				call.result.schemaVersion !== 1 ||
				typeof call.result.name !== "string" ||
				!call.result.name.trim()
			)
				throw invalidRunReceipt();
			return call.result.name;
		},
	};
}
