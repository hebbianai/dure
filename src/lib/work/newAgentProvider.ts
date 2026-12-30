import { type ProviderNotice, validProviderNotice } from "../../../cli/lib/contracts/launch-provider.mjs";
import { validAutomaticSelection } from "../../../cli/lib/contracts/provider-launch-selection.mjs";
import {
	parseAgentExecutionProfileV1, sameAgentExecutionProfileV1,
} from "@/lib/agents/chat/agentConversationContract";
import { invalidRunReceipt } from "@/lib/ipc/dureAgentRun";
import { isDureDomainIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import { asRecord } from "@/lib/payloadGuards";
import type { PreparedNewAgent, StartNewAgentRequest } from "./newAgentDraft";

export function autoPermission(permission: StartNewAgentRequest["permission"]) {
	return permission === "inherit" ? "require_approvals" : permission;
}

const modes = new Map([
	["require_approvals", "default"],
	["auto_edit", "auto_edit"],
	["bypass_approvals", "skip_permissions"],
]);

export function verifyProviderAuthority(
	start: PreparedNewAgent, plan: Record<string, unknown> | undefined, current: string,
) {
	const authority = asRecord(plan?.authority);
	const creator = start.route.backend;
	if (authority?.backendId !== creator.id ||
		(authority.backendGeneration !== creator.generation && authority.backendGeneration !== current))
		throw invalidRunReceipt();
}

/** Check both the prepared plan and the receipt before trusting its choice.
 * The displayed suggestion is never a credential or a start instruction. */
export function verifyAutoPlan(
	start: PreparedNewAgent,
	plan: Record<string, unknown> | undefined,
	current = start.route.backend.generation,
) {
	verifyProviderAuthority(start, plan, current);
	const { body } = start;
	const request = asRecord(plan?.request);
	const login = parseAgentExecutionProfileV1(request?.executionProfile);
	const permission = body.permissionOverride;
	if (!request || !isDureDomainIdV1(plan?.agentId) ||
		request.idempotencyKey !== body.idempotencyKey ||
		request.interactionPreference !== body.interactionPreference ||
		(body.interactionPreference === "native_cli" && asRecord(plan?.launch)?.interactionProfile !== "native_cli") ||
		!validAutomaticSelection(request.providerId, login, request.model, body.model as string | undefined) ||
		!login || (login.kind === "credential_reference" && !login.credential_generation) ||
		typeof permission !== "string" || !modes.has(permission) ||
		asRecord(plan?.providerLaunchDefaults)?.permissionOverride !== permission ||
		request.permissionMode !== modes.get(permission) ||
		request.effort !== body.effort ||
		(body.providerId !== "auto" && (request.providerId !== body.providerId ||
			!body.executionProfile || !sameAgentExecutionProfileV1(login, body.executionProfile))))
		throw invalidRunReceipt();
	return { provider: request.providerId, login, model: request.model };
}

export function acceptLaunchProvider(start: PreparedNewAgent, result: Record<string, unknown>): PreparedNewAgent {
	const receipt = asRecord(result.receipt);
	if (start.body.providerId !== "auto" || start.body.executionProfile || start.accountNotice ||
		result.schemaVersion !== 1 || receipt?.schemaVersion !== 1 ||
		result.accountNotice !== undefined || !validProviderNotice(result.providerNotice)) throw invalidRunReceipt();
	const { provider, login, model } = verifyAutoPlan(start, asRecord(receipt.plan));
	return {
		...start,
		body: { ...start.body, providerId: provider, executionProfile: login, ...(model ? { model } : {}) },
		providerNotice: result.providerNotice,
	};
}

export function validSavedAuto(
	request: Record<string, unknown>,
	body: Record<string, unknown>,
	notice: unknown,
): notice is ProviderNotice | undefined {
	if (request.cloud || request.accountChoice === "fixed" || request.accountId != null ||
		request.model != null || request.effort != null || body.effort !== undefined ||
		(request.interactionPreference !== undefined && request.interactionPreference !== "native_cli") ||
		body.interactionPreference !== request.interactionPreference ||
		body.permissionOverride !== autoPermission(request.permission as StartNewAgentRequest["permission"])) return false;
	if (body.providerId === "auto")
		return notice === undefined && body.executionProfile === undefined && body.model === undefined;
	const login = parseAgentExecutionProfileV1(body.executionProfile);
	return validProviderNotice(notice) && validAutomaticSelection(body.providerId, login, body.model) &&
		!!login && (login.kind === "provider_default" || !!login.credential_generation);
}
