import {
	parseRecoveryPolicy,
	parseRecoveryProfile,
	parseRecoveryWaits,
	parseSignedOutSwitches,
	type RecoveryAccount,
	type RecoveryGroup,
	type RecoveryPolicy,
	type RecoveryProfile,
	type RecoveryWaits,
} from "@/lib/agents/accountRecoveryContract";
import { t } from "@/lib/i18n";
import {
	createDureBackendRequester,
	type DureBackendInvoke,
	DureBackendRequestError,
} from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";

export interface RecoverySettingsSnapshot {
	providerId: string;
	policy: RecoveryPolicy | null;
	profiles: RecoveryProfile[];
	routeAuthority: DureBackendRouteAuthorityV1;
}

export function createAccountRecoveryClient(
	profileId: string,
	invokeCommand?: DureBackendInvoke,
) {
	const request = createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "provider_recovery_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "provider_recovery_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "provider_recovery_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
	function invalid(): never {
		throw new DureBackendRequestError(
			"provider_recovery_response_invalid",
			t("ipc.dureRun.invalidResponse"),
			{ kind: "contract" },
		);
	}
	return {
		async get(
			providerId: string,
			routeAuthority?: DureBackendRouteAuthorityV1,
		): Promise<RecoverySettingsSnapshot> {
			const response = await request(
				"provider_recovery.get",
				{ schemaVersion: 1, providerId },
				routeAuthority
					? { kind: "exact", authority: routeAuthority }
					: { kind: "complete_selected_snapshot" },
			);
			const policy =
				response.result.policy === null
					? null
					: parseRecoveryPolicy(response.result.policy);
			if (
				policy === undefined ||
				(policy && policy.providerId !== providerId) ||
				!Array.isArray(response.result.profiles)
			)
				invalid();
			const profiles = response.result.profiles.map(parseRecoveryProfile);
			if (
				profiles.some(
					(profile) => !profile || profile.providerId !== providerId,
				)
			)
				invalid();
			return {
				providerId,
				policy,
				profiles: profiles as RecoveryProfile[],
				routeAuthority: response.routeAuthority,
			};
		},
		async put(
			body: {
				providerId: string;
				expectedRevision: number;
				idempotencyKey: string;
				enabled: boolean;
				accounts: RecoveryAccount[];
				continueAfterReset?: boolean;
				/** The policy's groups as read, so saving keeps them. */
				groups?: RecoveryGroup[];
			},
			routeAuthority: DureBackendRouteAuthorityV1,
		): Promise<RecoveryPolicy> {
			const { continueAfterReset, groups, ...policyBody } = body;
			const response = await request(
				"provider_recovery.put",
				{
					schemaVersion: 1,
					...policyBody,
					// Each sent only when used: a backend that predates it then
					// keeps accepting the policy, and turning it off is omission.
					...(continueAfterReset ? { continueAfterReset } : {}),
					...(groups?.length ? { groups } : {}),
				},
				{ kind: "exact", authority: routeAuthority },
			);
			const policy = parseRecoveryPolicy(response.result.policy);
			if (
				!policy ||
				policy.providerId !== body.providerId ||
				policy.revision !== body.expectedRevision + 1
			)
				invalid();
			return policy;
		},
		/** Every Agent this backend continues on its own once its usage limit
		 * resets, and every terminal Agent whose expired sign-in it moves to
		 * another account. A backend without the list fails with its
		 * capability. */
		async waits(): Promise<RecoveryWaits> {
			const response = await request(
				"agent_recovery.waits",
				{ schemaVersion: 1 },
				{ kind: "complete_selected_snapshot" },
			);
			const waits = parseRecoveryWaits(response.result.waits);
			const signedOutSwitches = parseSignedOutSwitches(
				response.result.signedOutSwitches,
			);
			return waits && signedOutSwitches
				? { waits, signedOutSwitches }
				: invalid();
		},
	};
}
