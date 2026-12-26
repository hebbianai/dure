import { isHmuxSignInFailure } from "@/lib/hmux/failure/sessionFailure";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Whether this exact session generation ended because its provider stopped at
 * the sign-in screen, by the runtime's typed failure. Never read from terminal
 * output. */
export function exitedAtSignIn(
	{ hmuxSessionMetadata }: Pick<ReturnType<typeof useStore.getState>, "hmuxSessionMetadata">,
	{ runtimeBinding }: Agent,
): boolean {
	return (
		runtimeBinding?.runtime === "hmux_managed_v1" &&
		isHmuxSignInFailure(
			hmuxSessionMetadata[hmuxSessionMetadataKey(runtimeBinding.workspaceId, runtimeBinding.sessionId)]?.failure,
		)
	);
}

export const useExitedAtSignIn = (agent: Agent): boolean => useStore((state) => exitedAtSignIn(state, agent));
