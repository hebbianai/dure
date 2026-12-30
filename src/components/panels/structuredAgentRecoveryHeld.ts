import {
	formatRecoveryHeldDetail,
	type RecoveryGroupAccountNeed,
	type RecoveryHeldDetail,
	type RecoveryHold,
	type RecoveryObservation,
} from "@/lib/agents/accountRecoveryContract";
import type { StructuredAgentPaneRecoveryHeld } from "@/lib/agents/chat/structuredAgentPaneSurface";
import { t } from "@/lib/i18n";

/** What changes when a conversation's recovery moves on: a new attempt, its
 * turn's state, a stop, a wait or a new target. */
export function recoveryReadRevision(
	recovery: RecoveryObservation | null | undefined,
): string {
	return recovery
		? [
				recovery.attemptId,
				recovery.turnState ?? "",
				recovery.stopped?.kind ?? "",
				recovery.resumeAtMs ?? "",
				recovery.target?.profile.referenceId ?? "",
			].join(":")
		: "";
}

/** Pane text bounded to what the presentation carries. */
export function boundedPaneText(text: string | undefined): string | null {
	return text === undefined ? null : text.slice(0, 4_096);
}

/** Formats a conversation's recovery hold and detail text for the Chat pane
 * presentation without duplicating localized need strings in the panel. */
export function structuredAgentRecoveryHold({
	held,
	heldDetail,
	accountName,
	projectName,
	projectId,
	backendProfileId,
}: {
	readonly held?: RecoveryHold | null;
	readonly heldDetail?: RecoveryHeldDetail | null;
	readonly accountName?: string;
	readonly projectName?: string;
	readonly projectId: string;
	readonly backendProfileId?: string;
}): {
	readonly heldDetailText?: string;
	readonly held?: StructuredAgentPaneRecoveryHeld;
} {
	const heldDetailText = heldDetail?.keptFor
		? t("settings.accountKeep.refusal", {
				account: heldDetail.account,
				projects: heldDetail.keptFor.join(", "),
			})
		: formatRecoveryHeldDetail(heldDetail, {
		refusedReason: (target, source) =>
			t("agents.recovery.notInGroupWith", { target, source }),
		groupAccountsPrefix: (list) =>
			t("agents.recovery.groupAccounts", { accounts: list }),
		needs: {
			not_listed: t("agents.recovery.groupNeedNotListed"),
			signed_out: t("agents.recovery.groupNeedSignedOut"),
			full: t("agents.recovery.groupNeedFull"),
			same_login: t("agents.recovery.groupNeedSameLogin"),
			available: t("agents.recovery.groupNeedAvailable"),
		} satisfies Record<RecoveryGroupAccountNeed, string>,
	});
	const boundedHeldDetail =
		heldDetailText === undefined ? undefined : heldDetailText.slice(0, 4_096);
	return {
		heldDetailText,
		...(held
			? {
					held: {
						reason: held,
						account: accountName ?? t("common.default"),
						...(boundedHeldDetail ? { detail: boundedHeldDetail } : {}),
						...(held === "project_accounts"
							? {
									project: projectName ?? projectId,
									projectId,
									...(backendProfileId ? { profileId: backendProfileId } : {}),
								}
							: {}),
					},
				}
			: {}),
	};
}
