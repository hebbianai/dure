import { useEffect } from "react";
import { useExitedAtSignIn } from "@/components/sessions/useExitedAtSignIn";
import { agentCredentialReferenceId, loginAccount } from "@/lib/agents/agentLaunchCredential";
import { rereadLoginIdentity, useLoginIdentity, useLoginSignedInAt } from "@/lib/agents/loginIdentity";
import { hmuxSessionMetadataKey } from "@/lib/hmux/identity/hmuxSessionMetadata";
import { useStore } from "@/store";
import type { Agent } from "@/types";

const SETTLED = { signIn: false, signedOut: false, resume: true };

/** The login `agent` runs on, as its sign-in is noted. */
export function useWorkAgentLogin(agent: Agent) {
	const accounts = useStore((state) => state.accounts);
	const { provider, runtimeBinding } = agent;
	const referenceId = agentCredentialReferenceId(agent);
	if (runtimeBinding?.source === "ssh") return { provider, dir: undefined, server: { id: runtimeBinding.hostId, referenceId } };
	return { provider, server: undefined, dir: referenceId ? loginAccount(provider, referenceId, accounts, false)?.dir : undefined };
}

/** What an ended agent needs first. One that ended at its provider's sign-in
 * screen needs a sign-in, until one to its login has worked since. A stored
 * login can be expired, and one on a server isn't read, so only a login that
 * is known to be signed out rules a Resume out meanwhile. */
export function useWorkNeedsSignIn(agent: Agent): {
	readonly signIn: boolean;
	/** The login is known to be signed out. */
	readonly signedOut: boolean;
	readonly resume: boolean;
} {
	const exited = useExitedAtSignIn(agent);
	const binding = agent.runtimeBinding;
	const exitedAtMs = useStore((state) =>
		binding?.runtime === "hmux_managed_v1"
			? Number(state.hmuxSessionMetadata[hmuxSessionMetadataKey(binding.workspaceId, binding.sessionId)]?.failure?.occurredUnixMs ?? 0)
			: 0,
	);
	const login = useWorkAgentLogin(agent);
	const signedInAtMs = useLoginSignedInAt(login);
	const signIn = exited && !(signedInAtMs !== undefined && signedInAtMs > exitedAtMs);
	const referenceId = agentCredentialReferenceId(agent);
	const readable = !login.server && (!referenceId || login.dir !== undefined);
	const read = signIn && readable ? agent.provider : undefined;
	const { dir } = login;
	const identity = useLoginIdentity(read, dir);
	// It can be signed in outside Dure, in another window.
	useEffect(() => {
		if (!read) return;
		const reread = () => rereadLoginIdentity(read, dir);
		window.addEventListener("focus", reread);
		return () => window.removeEventListener("focus", reread);
	}, [read, dir]);
	if (!signIn) return SETTLED;
	const signedOut = identity?.status === "unauthenticated";
	// The Resume waits for the reading, rather than going away with it.
	return { signIn, signedOut, resume: !signedOut && (!read || identity !== null) };
}
