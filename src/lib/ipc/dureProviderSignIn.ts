import { t } from "@/lib/i18n";
import {
	createDureBackendRequester,
	type DureBackendInvoke,
	type DureBackendOperation,
	DureBackendRequestError,
} from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import type { Provider } from "@/types";
import {
	type ProviderSignInV1,
	validSignIn,
} from "../../../cli/lib/contracts/provider-sign-in.mjs";

// A provider's own sign-in, run by a backend on its host (#1803), as
// `dure accounts add` asks for it: only the page, the codes and its state
// cross to this computer.

export const SIGN_IN_CAPABILITY = "provider_credential_profile.sign_in.v1";

/** A read waits on the backend for a change, well inside the request's
 * deadline. */
const READ_WAIT_MS = 4_000;

/** One started sign-in, on the backend generation that runs it. */
export interface RunningSignIn {
	readonly signIn: ProviderSignInV1 & { readonly signInId: string };
	readonly authority: DureBackendRouteAuthorityV1;
}

export function createProviderSignInClient(
	profileId: string,
	providerId: Provider,
	invokeCommand?: DureBackendInvoke,
) {
	const request = createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "provider_credential_profile_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "provider_sign_in_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "provider_sign_in_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
	const checked = (
		result: unknown,
		target: { directory?: string; signInId?: string },
	) => {
		const signIn = validSignIn(result, { providerId, ...target });
		if (signIn) return signIn;
		throw new DureBackendRequestError(
			"provider_credential_profile_response_invalid",
			t("ipc.dureRun.invalidResponse"),
			{ kind: "contract" },
		);
	};
	/** Asks about the sign-in `running` names, on the backend that runs it. */
	const follow = async (
		operation: DureBackendOperation,
		{ signIn, authority }: RunningSignIn,
		body: Record<string, unknown> = {},
	): Promise<RunningSignIn> => {
		const { signInId, profileDirectoryName: directory } = signIn;
		const { result } = await request(
			operation,
			{ schemaVersion: 1, providerId, signInId, ...body },
			{ kind: "exact", authority },
		);
		return {
			signIn: { ...checked(result, { directory, signInId }), signInId },
			authority,
		};
	};
	return {
		/** Starts the provider's sign-in in the account folder `directory`, or
		 * in one the backend names. One it refused has no ID. */
		async start(directory?: string): Promise<{
			signIn: ProviderSignInV1;
			authority: DureBackendRouteAuthorityV1;
		}> {
			const { result, routeAuthority } = await request(
				"provider_credential_profile.sign_in.start",
				{
					schemaVersion: 1,
					providerId,
					...(directory ? { profileDirectoryName: directory } : {}),
				},
			);
			return { signIn: checked(result, { directory }), authority: routeAuthority };
		},
		/** The sign-in once it changes, or as it is after a few seconds. */
		read: (running: RunningSignIn) =>
			follow("provider_credential_profile.sign_in.read", running, {
				afterRevision: running.signIn.revision,
				waitMs: READ_WAIT_MS,
			}),
		/** Sends the provider the code its page showed. */
		answer: (running: RunningSignIn, answer: string) =>
			follow("provider_credential_profile.sign_in.answer", running, { answer }),
		cancel: (running: RunningSignIn) =>
			follow("provider_credential_profile.sign_in.cancel", running),
	};
}

export type ProviderSignInClient = ReturnType<typeof createProviderSignInClient>;
