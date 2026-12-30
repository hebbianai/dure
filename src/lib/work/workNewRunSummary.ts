import { accountChoiceLabel } from "@/lib/agents/agentAccountChoices";
import {
	launchPermissionLabel,
	permissionModeLabel,
	type LaunchPermissionSelection,
} from "@/lib/agents/providerPermissions";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import { t } from "@/lib/i18n";
import type { BackendLaunchPermissionState } from "@/lib/settings/backendLaunchFeatures";
import { PROVIDERS, type Provider } from "@/types";
import { type CloudPlace, cloudWriter } from "./cloudPlace";
import { checkoutLine } from "./newAgentCheckout";
import { providerChoiceLabel, providerRoomLabel } from "./launchProviderNotice";
import type { NewAgentCheckout, StartedNewAgent } from "./newAgentDraft";

export interface WorkNewRunSummaryPart {
	key: string;
	text: string;
	tone?: "danger";
}

export interface WorkNewRunSummaryInput {
	provider: Provider;
	suggestion?: StartedNewAgent["providerNotice"];
	hostId: string | null;
	hostName: string;
	hasRemoteHosts: boolean;
	cloud?: CloudPlace;
	cloudIfPossible?: true;
	environmentName?: string;
	isRepo: boolean;
	checkout: NewAgentCheckout;
	accountId: string | null;
	accountChoices: readonly AccountChoice[];
	weeklyPercent: number | null;
	model: string | null;
	modelLabel?: string;
	effort: string | null;
	effortLabel?: string;
	permission: LaunchPermissionSelection;
	/** Effective inherited approval mode & origin on the target remote backend,
	 * when targeting a server with a Dure backend (never local or cloud). */
	remotePermission?: BackendLaunchPermissionState;
}

/** Display label and danger tone for a remote backend's effective approval
 * mode and origin. Shared between the closed run summary and the Permissions
 * submenu so both stay in lockstep. */
export function remotePermissionSummary(
	permission: LaunchPermissionSelection,
	remotePermission: BackendLaunchPermissionState,
	host: string,
): { text: string; tone?: "danger" } | null {
	if (permission !== "inherit") {
		return {
			text: t("work.new.permissionOrigin.override", {
				mode: launchPermissionLabel(permission),
			}),
			...(permission === "bypass_approvals" ? { tone: "danger" as const } : {}),
		};
	}
	if (remotePermission.status === "ready") {
		const { mode, origin } = remotePermission.resolved;
		const modeLabel = permissionModeLabel(mode);
		return {
			text:
				origin === "backend_default"
					? t("work.new.permissionOrigin.serverDefault", {
							mode: modeLabel,
							host,
						})
					: t("work.new.permissionOrigin.serverFallback", {
							mode: modeLabel,
							host,
						}),
			...(mode === "skip_permissions" ? { tone: "danger" as const } : {}),
		};
	}
	if (remotePermission.status === "unreadable") {
		return { text: t("work.new.permissionOrigin.unavailable", { host }) };
	}
	return null;
}

/**
 * Compact closed-trigger summary for Work + New run settings.
 *
 * Defaults stay quiet so a fresh newcomer sees only the active provider (and
 * weekly usage once known), while non-default choices and multi-host or
 * multi-account setups stay explicit. For a remote server backend, the target
 * backend's effective approval mode and origin always stay visible.
 */
export function buildWorkNewRunSummary(
	input: WorkNewRunSummaryInput,
): WorkNewRunSummaryPart[] {
	const parts: WorkNewRunSummaryPart[] = [];
	const cloud = input.cloud || input.cloudIfPossible ? cloudWriter(input.provider) : undefined;

	if (input.cloud && cloud) {
		parts.push({ key: "host", text: t("work.cloud.on", { name: cloud.name }) });
	} else if (cloud) {
		parts.push({ key: "host", text: t("work.place.ifPossible", { name: cloud.name }) });
	} else if (input.hostId !== null || input.hasRemoteHosts) {
		parts.push({ key: "host", text: input.hostName });
	}

	const place =
		input.cloud || !input.isRepo ? undefined : checkoutLine(input.checkout);
	if (place) {
		parts.push({ key: "place", text: place });
	}

	if (input.environmentName) {
		parts.push({ key: "environment", text: input.environmentName });
	}

	if (input.suggestion) {
		const room = providerRoomLabel(input.suggestion);
		parts.push({ key: "provider", text: providerChoiceLabel(input.suggestion) });
		if (room) parts.push({ key: "room", text: room });
	} else {
		const selectedAccount = input.accountChoices.find(
			(account) => account.id === input.accountId,
		);
		if (selectedAccount || input.accountChoices.length > 0) {
			parts.push({
				key: "account",
				text: selectedAccount
					? accountChoiceLabel(selectedAccount)
					: t("agents.quickDispatch.defaultAccount"),
			});
		}

		parts.push({ key: "provider", text: PROVIDERS[input.provider].label });

		if (input.weeklyPercent != null) {
			parts.push({
				key: "weekly",
				text: t("work.new.weekUse", { percent: input.weeklyPercent }),
			});
		}
	}

	if (!input.cloud) {
		if (input.model) {
			parts.push({
				key: "model",
				text: input.modelLabel ?? input.model,
			});
		}

		if (input.effort) {
			parts.push({
				key: "effort",
				text: t("work.new.effortSummary", {
					effort: input.effortLabel ?? input.effort,
				}),
			});
		}

		if (input.hostId !== null && input.remotePermission !== undefined) {
			const part = remotePermissionSummary(
				input.permission,
				input.remotePermission,
				input.hostName,
			);
			if (part) parts.push({ key: "permission", ...part });
		} else if (input.permission !== "inherit") {
			parts.push({
				key: "permission",
				text: launchPermissionLabel(input.permission),
				...(input.permission === "bypass_approvals"
					? { tone: "danger" as const }
					: {}),
			});
		}
	}

	return parts;
}
