import { useExitedAtSignIn } from "@/components/sessions/useExitedAtSignIn";
import { agentCredentialReferenceId, loginAccount } from "@/lib/agents/agentLaunchCredential";
import { useLoginIdentity, useLoginSignedInAt } from "@/lib/agents/loginIdentity";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** The login `agent` runs on, as its sign-in is noted; undefined for an account
 * this app no longer lists. */
export function useWorkAgentLogin(agent: Agent | undefined) {
	const accounts = useStore((state) => state.accounts);
	if (!agent) return undefined;
	const { provider, runtimeBinding } = agent;
	const referenceId = agentCredentialReferenceId(agent);
	if (runtimeBinding?.source === "ssh") return { provider, dir: undefined, server: { id: runtimeBinding.hostId, referenceId } };
	if (!referenceId) return { provider, dir: undefined, server: undefined };
	const account = loginAccount(provider, referenceId, accounts, false);
	return account && { provider, dir: account.dir, server: undefined };
}

/** What an ended agent needs first. One that ended at its provider's sign-in
 * screen needs a sign-in, until one to its login has worked since. A stored
 * login can be expired, and one on a server isn't read, so that says nothing. */
export function useWorkNeedsSignIn(agent: Agent | undefined): {
	readonly signIn: boolean;
	/** The login is known to be signed out: a Resume would stop there again. */
	readonly signedOut: boolean;
} {
	const exited = useExitedAtSignIn(agent);
	const binding = agent?.runtimeBinding;
	const exitedAtMs = useStore((state) =>
		binding?.runtime === "hmux_managed_v1"
			? Number(state.hmuxSessionMetadata[hmuxSessionMetadataKey(binding.workspaceId, binding.sessionId)]?.failure?.occurredUnixMs ?? 0)
			: 0,
	);
	const login = useWorkAgentLogin(agent);
	const signedInAtMs = useLoginSignedInAt(login);
	const signIn = exited && !(signedInAtMs !== undefined && signedInAtMs > exitedAtMs);
	const read = agent && signIn && login && !login.server ? agent.provider : undefined;
	const identity = useLoginIdentity(read, login?.dir);
	return { signIn, signedOut: signIn && identity?.status === "unauthenticated" };
}
