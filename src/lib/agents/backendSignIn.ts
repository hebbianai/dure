import { refreshBackendLogins } from "@/lib/agents/backendLoginRegistry";
import { registeredLoginDirectory } from "@/lib/agents/registeredLoginAccounts";
import {
	dureBackendAuthorityChanged,
	dureBackendReachFailure,
	dureBackendRefusedForGood,
	DureBackendRequestError,
} from "@/lib/ipc/dureBackend";
import { registerDureProviderCredentialProfile } from "@/lib/ipc/dureProviderCredentialProfile";
import {
	createProviderSignInClient,
	type ProviderSignInClient,
	type RunningSignIn,
} from "@/lib/ipc/dureProviderSignIn";
import type { Provider } from "@/types";
import {
	type ProviderSignInV1,
	validSignInName,
} from "../../../cli/lib/contracts/provider-sign-in.mjs";

// Signing a login in on a remote backend's host from the app (#2298), with the
// operations `dure accounts add` uses: the backend runs the provider's own
// sign-in there, this follows it and registers the folder once it signed in.

/** Why a sign-in ended without signing in. */
export type BackendSignInFailure =
	| "unreachable"
	| "outdated"
	| "restarted"
	| "busy"
	| "name_taken"
	| "expired"
	| "canceled"
	/** Nobody asked the backend about it for a while. */
	| "abandoned"
	| "cli_missing"
	/** Signed in, but the backend didn't take the account. */
	| "not_added"
	| "refused";

export type BackendSignInState =
	| { readonly kind: "starting" }
	| {
			readonly kind: "waiting";
			readonly url: string;
			/** The code to enter on the page. */
			readonly code?: string;
			/** The page shows a code to send back. */
			readonly asksForCode: boolean;
			/** The provider's own word on the last code sent back. */
			readonly notice?: string;
	  }
	/** Signed in; the backend registers the account and lists it. */
	| { readonly kind: "finishing" }
	/** Signed in, registered and listed: the folder's name after its
	 * provider's prefix. */
	| { readonly kind: "done"; readonly name: string }
	| {
			readonly kind: "failed";
			readonly reason: BackendSignInFailure;
			/** The backend's code and words, for the details. */
			readonly detail: string;
			/** The folder it ran in, for another try there. */
			readonly directory?: string;
	  };

const MIN_READ_INTERVAL_MS = 1_000;
/** Requests that fail in a row before the sign-in is given up. */
const MAX_FAILURES = 3;

const FAILURES: Readonly<Record<string, BackendSignInFailure>> = {
	provider_sign_in_unsupported: "outdated",
	provider_sign_in_busy: "busy",
	provider_sign_in_name_conflict: "name_taken",
	provider_sign_in_expired: "expired",
	provider_sign_in_canceled: "canceled",
	provider_sign_in_abandoned: "abandoned",
	provider_sign_in_not_found: "restarted",
	provider_executable_not_found: "cli_missing",
	provider_executable_not_executable: "cli_missing",
	provider_executable_lookup_failed: "cli_missing",
	provider_executable_path_missing: "cli_missing",
};

function failed(
	{ code, message }: { code: string; message?: string },
	directory?: string,
	reason: BackendSignInFailure = FAILURES[code] ?? "refused",
): BackendSignInState {
	return {
		kind: "failed",
		reason,
		detail: message ? `${code}: ${message}` : code,
		...(directory ? { directory } : {}),
	};
}

/** What a request that never ran on its backend means for the sign-in. */
const REACH = {
	unreachable: "unreachable",
	moved: "unreachable",
	shared: "unreachable",
	replaced: "restarted",
	outdated: "outdated",
} as const;

function requestFailed(
	error: unknown,
	directory: string | undefined,
	signedIn: boolean,
): BackendSignInState {
	if (!(error instanceof DureBackendRequestError))
		return failed({ code: "refused", message: String(error) }, directory);
	const reach = dureBackendReachFailure(error);
	return failed(
		error,
		directory,
		reach
			? REACH[reach]
			: dureBackendAuthorityChanged(error)
				? "restarted"
				: signedIn
					? "not_added"
					: undefined,
	);
}

function stateOf(signIn: ProviderSignInV1): BackendSignInState {
	if (signIn.stage === "failed")
		return failed(
			signIn.failure ?? { code: "provider_sign_in_refused" },
			signIn.profileDirectoryName,
		);
	const { url, code, asksForCode, notice } = signIn;
	return signIn.stage === "waiting_for_person" && url
		? { kind: "waiting", url, code, asksForCode, notice }
		: { kind: "starting" };
}

/** The folder of an account a person names, or what is wrong with the name.
 * Without one the backend names the folder. */
export function newAccountDirectory(
	provider: Provider,
	typed: string,
	accounts: readonly { readonly id: string; readonly name: string }[],
): { directory?: string; problem?: "invalid" | "taken" } {
	const name = typed.trim().toLowerCase();
	if (!name) return {};
	if (!validSignInName(name)) return { problem: "invalid" };
	const directory = `${provider}-${name}`;
	const taken = accounts.some(
		(account) =>
			account.name.trim().toLowerCase() === name ||
			registeredLoginDirectory(provider, account.id)?.toLowerCase() ===
				directory,
	);
	return taken ? { problem: "taken" } : { directory };
}

/** Whether a sign-in can name `directory`: the backend takes no other. */
export function canSignInDirectory(
	provider: Provider,
	directory: string | undefined,
): directory is string {
	return (
		directory?.startsWith(`${provider}-`) === true &&
		validSignInName(directory.slice(provider.length + 1))
	);
}

export interface BackendSignInRun {
	/** Sends the code the page showed; rejects when it couldn't be sent. */
	answer(code: string): Promise<void>;
	/** Ends the sign-in on the backend. One that just signed in is not added;
	 * one already being added still is, and is reported as done. */
	cancel(): void;
}

export interface BackendSignInTarget {
	readonly profileId: string;
	readonly provider: Provider;
	/** The account folder; without one the backend names it. */
	readonly directory?: string;
	/** The folder is a registered account's. A new account never signs in over
	 * a registered one. */
	readonly again: boolean;
}

/** The sign-ins being canceled on each backend: a start in the same folder
 * would join one that still runs. */
const canceling = new Map<string, Promise<unknown>>();

const wait = (ms: number) =>
	new Promise<void>((resolve) => setTimeout(resolve, ms));

/** `request`, again while it fails in a way that may pass. */
async function persistently<T>(request: () => Promise<T>): Promise<T> {
	for (let failures = 1; ; failures += 1) {
		try {
			return await request();
		} catch (error) {
			if (
				failures > MAX_FAILURES ||
				dureBackendRefusedForGood(error) ||
				dureBackendAuthorityChanged(error)
			)
				throw error;
			await wait(MIN_READ_INTERVAL_MS);
		}
	}
}

/** Starts the sign-in and reports each state of it until it ends. */
export function runBackendSignIn(
	{ profileId, provider, directory, again }: BackendSignInTarget,
	onState: (state: BackendSignInState) => void,
	client: ProviderSignInClient = createProviderSignInClient(
		profileId,
		provider,
	),
): BackendSignInRun {
	let canceled = false;
	let current: RunningSignIn | undefined;
	const finished = () =>
		current?.signIn.stage === "signed_in" || current?.signIn.stage === "failed";
	const report = (state: BackendSignInState) => {
		if (!canceled) onState(state);
	};
	/** Takes a newer state: an answer and a read can come back out of order. */
	const take = (next: RunningSignIn) => {
		if (current && next.signIn.revision < current.signIn.revision) return;
		current = next;
		if (next.signIn.stage !== "signed_in") report(stateOf(next.signIn));
	};
	const end = async () => {
		if (current && !finished()) await client.cancel(current).catch(() => {});
	};

	const follow = async () => {
		report({ kind: "starting" });
		await canceling.get(profileId);
		if (canceled) return;
		const { signIn, authority } = await client.start(directory);
		const { signInId } = signIn;
		if (signInId === undefined) return report(stateOf(signIn));
		current = { signIn: { ...signIn, signInId }, authority };
		if (!again && signIn.registeredAs !== undefined) {
			await end();
			return report(
				failed(
					{ code: "provider_sign_in_name_conflict" },
					signIn.profileDirectoryName,
				),
			);
		}
		take(current);
		while (!finished()) {
			if (canceled) return end();
			const before = current;
			const startedAt = Date.now();
			take(await persistently(() => client.read(before)));
			const left = MIN_READ_INTERVAL_MS - (Date.now() - startedAt);
			if (current.signIn.revision === before.signIn.revision && left > 0)
				await wait(left);
		}
		if (current.signIn.stage !== "signed_in" || canceled) return;
		report({ kind: "finishing" });
		const { profileDirectoryName, registeredAs } = current.signIn;
		// Registering again also binds a folder that was replaced since.
		await persistently(() =>
			registerDureProviderCredentialProfile(
				{
					providerId: provider,
					referenceId: registeredAs ?? profileDirectoryName,
					profileDirectoryName,
				},
				{ profileId, routeAuthority: authority },
			),
		);
		await refreshBackendLogins(profileId, provider);
		// Said even once canceled: the account is there, and its list shows it.
		onState({
			kind: "done",
			name: profileDirectoryName.slice(provider.length + 1),
		});
	};
	const following = follow().catch(async (error: unknown) => {
		const ran = current?.signIn.profileDirectoryName ?? directory;
		await end();
		report(
			requestFailed(error, ran, current?.signIn.stage === "signed_in"),
		);
	});

	return {
		async answer(code) {
			if (current) take(await client.answer(current, code));
		},
		cancel() {
			if (canceled) return;
			canceled = true;
			// A start still on its way is canceled once it names its sign-in.
			canceling.set(
				profileId,
				Promise.all([canceling.get(profileId), current ? end() : following]),
			);
		},
	};
}
