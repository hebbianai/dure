// SSH Host projection, registration decisions and the forwards the person
// keeps to each Host's ports. Host creation and mutation belong to the
// durable credential lifecycle, never this view slice.

import type { RemoteShellHostDraft } from "@/lib/hmux/remote/remoteHmuxShellRegistration";
import {
	type SavedPortForwards,
	withoutHostsPortForwards,
	withoutSavedPortForward,
	withSavedPortForward,
} from "@/lib/ssh/savedPortForwards";
import type { RemotePortForwardV1 } from "@/lib/ssh/remotePorts";
import type { SshHostConfig } from "@/types";

interface SshRegistrationDecision {
	readonly requestId: string;
	readonly candidate: RemoteShellHostDraft;
	readonly expiresAt: number;
	readonly response: Promise<boolean>;
	readonly answer: (accepted: boolean) => void;
}

export interface SshHostsStoreSlice {
	sshHosts: SshHostConfig[];
	/** Forwards to reopen at launch, by Host (`remotePortForwardLifecycle.ts`). */
	savedPortForwards: SavedPortForwards;
	/** Keeps a forward for `host` as it was when the forward opened. */
	rememberPortForward: (
		host: Pick<SshHostConfig, "id" | "registrationGeneration">,
		forward: Pick<RemotePortForwardV1, "remotePort" | "remoteAddress">,
	) => void;
	forgetPortForward: (hostId: string, remotePort: number) => void;
	forgetHostsPortForwards: (hostIds: readonly string[]) => void;
	sshRegistrationDecisions: readonly SshRegistrationDecision[];
	requestSshRegistrationDecision: (
		requestId: string,
		candidate: RemoteShellHostDraft,
		lifetimeMs: number,
	) => Promise<boolean>;
}

type SliceSet = (
	updater: (
		state: SshHostsStoreSlice,
	) => SshHostsStoreSlice | Partial<SshHostsStoreSlice>,
) => void;

export function createSshHostsStoreSlice(
	set: SliceSet,
	get: () => SshHostsStoreSlice,
): SshHostsStoreSlice {
	// An unchanged list leaves the state as it is, so nothing is written.
	const setSavedPortForwards = (
		change: (saved: SavedPortForwards) => SavedPortForwards,
	) =>
		set((state) => {
			const savedPortForwards = change(state.savedPortForwards);
			return savedPortForwards === state.savedPortForwards
				? state
				: { savedPortForwards };
		});
	return {
		sshHosts: [],
		savedPortForwards: {},
		sshRegistrationDecisions: [],

		rememberPortForward: (host, forward) =>
			setSavedPortForwards((saved) =>
				withSavedPortForward(saved, host, forward),
			),
		forgetPortForward: (hostId, remotePort) =>
			setSavedPortForwards((saved) =>
				withoutSavedPortForward(saved, hostId, remotePort),
			),
		forgetHostsPortForwards: (hostIds) =>
			setSavedPortForwards((saved) =>
				withoutHostsPortForwards(saved, hostIds),
			),

		requestSshRegistrationDecision: (requestId, candidate, lifetimeMs) => {
			const current = get().sshRegistrationDecisions.find(
				(entry) => entry.requestId === requestId,
			);
			if (current) return current.response;
			let respond!: (accepted: boolean) => void;
			const response = new Promise<boolean>((resolve) => {
				respond = resolve;
			});
			const decision: SshRegistrationDecision = {
				requestId,
				candidate,
				response,
				expiresAt: performance.now() + lifetimeMs,
				answer: (accepted) => {
					if (!get().sshRegistrationDecisions.includes(decision)) return;
					clearTimeout(timer);
					set((state) => ({
						sshRegistrationDecisions: state.sshRegistrationDecisions.filter(
							(entry) => entry !== decision,
						),
					}));
					// Native admission still decides whether this answer is live.
					respond(accepted && performance.now() < decision.expiresAt);
				},
			};
			const timer = setTimeout(() => decision.answer(false), lifetimeMs);
			set((state) => ({
				sshRegistrationDecisions: [...state.sshRegistrationDecisions, decision],
			}));
			return response;
		},
	};
}
