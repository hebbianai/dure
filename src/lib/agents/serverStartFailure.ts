import { serverSignInNeeded } from "@/lib/agents/serverSignIn";
import { hostToolsSentence } from "@/lib/ssh/hostToolsFailure";

/** What a person reads of a start on a server that failed for a reason only a
 * server has: it has no sign-in for the account, or its tools could not be
 * downloaded. Undefined for any other failure. */
export function serverStartFailure(failure: unknown): string | undefined {
	return serverSignInNeeded(failure) ?? hostToolsSentence(failure);
}
