import type { ResumeChoice } from "@/lib/agents/inputReason";
import { createDureBackendRequester, type DureBackendInvoke, DureBackendRequestError } from "./dureBackend";
import type { DureBackendRouteAuthorityV1 } from "./dureBackendRoute";

export type ResumePreference = ResumeChoice | "ask";

export interface ResumePreferenceSnapshot {
	readonly choice: ResumePreference;
	readonly routeAuthority: DureBackendRouteAuthorityV1;
}

/** Reads this computer's preference. A change names the exact backend
 * and the choice shown, so a newer answer on another screen wins. */
export async function resumePreference(
	change?: { previous: ResumePreferenceSnapshot; choice: ResumePreference },
	invokeCommand?: DureBackendInvoke,
): Promise<ResumePreferenceSnapshot> {
	const request = createDureBackendRequester({
		profileId: "local",
		invokeCommand,
		invalidResponseCode: "agent_runtime_transition_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "resume_choice_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "resume_choice_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
	const { result, routeAuthority } = change
		? await request(
				"agent_runtime.resume_choice.set",
				{ schemaVersion: 1, choice: change.choice, expectedChoice: change.previous.choice },
				{ kind: "exact", authority: change.previous.routeAuthority },
			)
		: await request(
				"agent_runtime.resume_choice.get",
				{ schemaVersion: 1 },
				{ kind: "complete_selected_snapshot" },
			);
	const { choice } = result;
	if (routeAuthority.profileId !== "local" || (choice !== "ask" && choice !== "summary" && choice !== "full") ||
		(change && change.choice !== choice)) {
		throw new DureBackendRequestError("agent_runtime_transition_response_invalid", "ipc.dureRun.invalidResponse", { kind: "contract" });
	}
	return { choice, routeAuthority };
}

/** Only the local app can save a choice together with the one answer. */
export function rememberResumeAnswer(
	body: Record<string, unknown>,
	authority: DureBackendRouteAuthorityV1,
	options: Omit<Parameters<typeof createDureBackendRequester>[0], "profileId">,
) {
	return createDureBackendRequester({ profileId: "local", ...options })(
		"agent_runtime.resume_choice.answer", body, { kind: "exact", authority },
	);
}
