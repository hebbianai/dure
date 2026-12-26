import { finalCloudChatText } from "@/lib/agents/chat/finalCloudChat";
import { t } from "@/lib/i18n";
import { DureAgentRuntimeSourceActiveError } from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { useStore } from "@/store";

/** The backend's refusals Update agents can say in a sentence of its own,
 * by code. */
const SENTENCES: Readonly<Record<string, string>> = {
	// A turn ran but the Host named no conversation, or it can't tell: a
	// restart could start a new one in its place (#2821).
	agent_runtime_provider_conversation_unavailable:
		"agents.update.state.conversationUnknown",
	cloud_runtime_unsupported: "agents.restart.cloud",
};

/** What a refused restart says in its row and pane: the app's sentence for
 * the backend's code, or for a session kept on its own failed login (#2662)
 * or for another session's claim on its conversation (#2880), or none, and
 * the row then says only that the agent wasn't updated. A row never shows a
 * code or the backend's own text; those go to the log (#2821). */
export function agentUpdateRefusal(agentId: string, error: unknown): string {
	if (
		error instanceof DureAgentRuntimeSourceActiveError &&
		(error.loginFailure || error.writerHeld)
	)
		return error.message;
	const requestError =
		error instanceof DureAgentRuntimeSourceActiveError
			? error.requestError
			: error;
	const code =
		requestError instanceof DureBackendRequestError
			? requestError.code
			: undefined;
	if (code === "cloud_not_resumable") {
		const agent = useStore.getState().agents.find((one) => one.id === agentId);
		return agent ? finalCloudChatText(agent.provider) : t("agents.restart.cloud");
	}
	const key = code === undefined ? undefined : SENTENCES[code];
	if (key !== undefined) return t(key);
	console.warn("[agent update] no sentence for this answer", {
		agentId,
		code,
		reason:
			requestError instanceof DureBackendRequestError
				? requestError.details?.reasonCode
				: undefined,
		message: error instanceof Error ? error.message : String(error),
	});
	return "";
}
