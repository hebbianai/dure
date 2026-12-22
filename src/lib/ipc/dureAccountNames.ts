import { t } from "@/lib/i18n";
import {
	createDureBackendRequester,
	DureBackendRequestError,
} from "@/lib/ipc/dureBackend";
import { asRecord as record } from "@/lib/payloadGuards";
import type { Provider } from "@/types";

// The names this computer's backend keeps for the logins the app registers
// there (#2659), and forgetting an account's ID there (#3202). Only that
// backend is asked, so a backend over SSH is never checked for these
// capabilities (#1751).

/** The capability of a backend that keeps a name for each registered login.
 * One without it keeps none, and an account's name stays the app's own. */
export const ACCOUNT_NAME_CAPABILITY = "provider_credential_profile.rename.v1";

const requester = () =>
	createDureBackendRequester({
		profileId: "local",
		invalidResponseCode: "provider_credential_profile_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "provider_credential_profile_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "provider_credential_profile_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});

function contractError() {
	return new DureBackendRequestError(
		"provider_credential_profile_response_invalid",
		t("ipc.dureRun.invalidResponse"),
		{ kind: "contract" },
	);
}

/** Names the login registered under `referenceId`, any of its IDs, for the
 * app, the CLI and the phone. Returns the name the backend keeps. Fails with
 * `provider_credential_profile_name_taken` when another login of the
 * provider has it in any case, `provider_credential_profile_unregistered`
 * when no login has the ID, and with `ACCOUNT_NAME_CAPABILITY` on a backend
 * that keeps no names. */
export async function renameDureProviderCredentialProfile(request: {
	providerId: Provider;
	referenceId: string;
	name: string;
}): Promise<string> {
	const response = await requester()("provider_credential_profile.rename", {
		schemaVersion: 1,
		...request,
	});
	const name = record(response.result.name)?.name;
	if (response.result.schemaVersion !== 1 || typeof name !== "string" || !name) {
		throw contractError();
	}
	return name;
}

/** Forgets the name of the login registered under `referenceId`, any of its
 * IDs, once the app no longer lists the account: the name then selects
 * nothing and another login may take it. The login stays registered. Fails
 * with `provider_credential_profile_unregistered` when no login has the ID,
 * and on a backend that keeps no names. */
export async function clearDureProviderCredentialProfileName(request: {
	providerId: Provider;
	referenceId: string;
}): Promise<void> {
	const response = await requester()("provider_credential_profile.clear_name", {
		schemaVersion: 1,
		...request,
	});
	if (response.result.schemaVersion !== 1) throw contractError();
}

/** Forgets the account ID `referenceId` on this computer's backend, as when
 * a person removes the account from the app (#3202). Its folder stays, and so
 * does the login under any other ID it has; an agent running on it keeps
 * running. Resolves whether the ID was registered: forgetting it again, or an
 * ID never registered, forgets nothing. */
export async function forgetDureProviderCredentialProfile(request: {
	providerId: Provider;
	referenceId: string;
}): Promise<boolean> {
	const response = await requester()(
		"provider_credential_profile.forget",
		{ schemaVersion: 1, ...request },
	);
	const forgotten = record(response.result.forgotten);
	if (
		response.result.schemaVersion !== 1 ||
		forgotten?.providerId !== request.providerId ||
		forgotten.referenceId !== request.referenceId ||
		typeof forgotten.registered !== "boolean"
	) {
		throw contractError();
	}
	return forgotten.registered;
}
