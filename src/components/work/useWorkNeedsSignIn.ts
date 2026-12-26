import { create } from "zustand";
import { useExitedAtSignIn } from "@/components/sessions/useExitedAtSignIn";
import { agentCredentialReferenceId, loginAccount } from "@/lib/agents/agentLaunchCredential";
import { useLoginIdentity } from "@/lib/agents/loginIdentity";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** The ended sessions whose login was signed in from Work since. */
export const useSignedInSince = create<Readonly<Record<string, true>>>()(() => ({}));

/** Whether `agent` ended at its provider's sign-in screen and its login is
 * still signed out, as far as is known: a Resume would stop there again. A
 * login on this computer is also read itself, since it can be signed in
 * anywhere; one on a server only counts once signed in from here. */
export function useWorkNeedsSignIn(agent: Agent): boolean {
	const exited = useExitedAtSignIn(agent);
	const signedIn = useSignedInSince((state) => state[agent.sessionId] === true);
	const accounts = useStore((state) => state.accounts);
	const here = agent.runtimeBinding?.source === "local";
	const referenceId = agentCredentialReferenceId(agent);
	const account = referenceId ? loginAccount(agent.provider, referenceId, accounts, false) : undefined;
	const read = exited && here && (!referenceId || account !== undefined);
	const identity = useLoginIdentity(read ? agent.provider : undefined, account?.dir);
	return exited && !signedIn && identity?.status !== "authenticated";
}
