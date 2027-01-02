import type { AgentTimelineSettledPageV1 } from "./agentConversationContract";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { privateRefusal, privateRefusalMessage } from "@/lib/work/privateDetails";

export interface CloudInputRefusal {
	readonly code: string;
	readonly message: string;
	readonly clientMessageId?: string;
}

/** A final answer of the provider gives the cloud message back: the backend
 * keeps that answer, so Retry could only repeat it. After `cloud_turn_failed`
 * the cloud may have the message, and the failed turn says to check the
 * thread. A delivery without an answer keeps its input ID for Retry. */
export function cloudInputRefusal(
	error: unknown,
	page?: AgentTimelineSettledPageV1,
): CloudInputRefusal | undefined {
	if (
		!(error instanceof DureBackendRequestError) ||
		error.code !== "agent_conversation_provider_failed" ||
		error.failure.kind !== "operation" ||
		error.failure.disposition !== "terminal" ||
		page?.binding.providerId !== "codex"
	) return;
	const { providerCode, clientMessageId } = error.details ?? {};
	if (typeof providerCode !== "string") return;
	// Failure::record qualifies the two limit codes shared with local providers.
	const code =
		page.place?.kind === "cloud" &&
		(providerCode === "usage_limit" || providerCode === "rate_limit")
			? `cloud_${providerCode}`
			: providerCode;
	if (!code.startsWith("cloud_")) return;
	return {
		code,
		message: error.message,
		clientMessageId: typeof clientMessageId === "string" ? clientMessageId : undefined,
	};
}

export function agentChatErrorMessage(error: unknown): string {
	const refused = privateRefusal(error);
	if (refused) return privateRefusalMessage(refused);
	return error instanceof Error && error.message
		? error.message
		: String(error);
}

export function shouldReconnectAgentChat(error: unknown): boolean {
	if (!(error instanceof DureBackendRequestError)) return true;
	return (
		error.failure.kind === "transport" ||
		error.failure.kind === "authority_changed" ||
		(error.failure.kind === "operation" &&
			error.failure.disposition !== "terminal")
	);
}
