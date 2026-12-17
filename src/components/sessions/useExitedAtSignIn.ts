import { isHmuxSignInFailure } from "@/lib/hmux/failure/sessionFailure";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Whether this exact session generation ended because its provider stopped at
 * the sign-in screen, by the runtime's typed failure. Never read from terminal
 * output. */
export function useExitedAtSignIn(agent: Agent): boolean {
	const binding = agent.runtimeBinding;
	return useStore((state) =>
		binding?.runtime === "hmux_managed_v1"
			? isHmuxSignInFailure(
					state.hmuxSessionMetadata[
						hmuxSessionMetadataKey(binding.workspaceId, binding.sessionId)
					]?.failure,
				)
			: false,
	);
}
