import { allFullUntil, providerRefusal, type ProviderLogin } from "../../../cli/lib/contracts/launch-provider.mjs";
import { parseAgentExecutionProfileV1 } from "@/lib/agents/chat/agentConversationContract";
import { PROVIDER_IDS } from "@/lib/agents/providerCatalog";
import { t } from "@/lib/i18n";
import { DureAgentRunError } from "@/lib/ipc/dureAgentRun";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { momentLabel } from "@/lib/ui/moment";
import { autoPermission } from "./newAgentProvider";
import type { NewAgentChoices, StartNewAgentRequest } from "./newAgentDraft";

export function refusedProviderChoice(cause: unknown) {
	if (!(cause instanceof DureBackendRequestError || cause instanceof DureAgentRunError) ||
		cause.code !== "agent_spawn_no_provider_room") return undefined;
	return providerRefusal(cause.details);
}

/** A provider without a login can explain an omission, never supply a start. */
export type ProviderRefusalView = ReturnType<typeof providerRefusal>;

function kindReset(refusal: ProviderRefusalView, now: number) {
	return refusal.services?.length ? undefined : allFullUntil(refusal, now);
}

/** A single account's limit says nothing about the other candidates. */
export function kindRefusalLabels(refusal: ProviderRefusalView, now: number) {
	const reset = kindReset(refusal, now);
	const pill = reset ? t("work.launch.noRoom") : t("work.launch.cannotStart");
	return {
		pill,
		preview: reset ? t("work.launch.noRoomUntil", { time: momentLabel(reset, now) }) : pill,
	};
}

export function refusalSummary(refusal: ProviderRefusalView, now: number, byKind = false) {
	const reset = byKind ? kindReset(refusal, now) : allFullUntil(refusal, now);
	if (byKind && refusal.services && [...(refusal.logins ?? []), ...refusal.services]
		.every(({ reason }) => reason === "not_listed" || reason === "unsupported"))
		return t("work.new.kindNoModel");
	if (byKind) return reset ? t("work.new.kindAllFull", { time: momentLabel(reset, now) }) : t("work.new.kindNoRoom");
	return reset ? t("work.new.providerAllFull", { time: momentLabel(reset, now) }) : t("work.new.providerNoRoom");
}

export function providerReason(reason: string) {
	switch (reason) {
		case "not_listed": return t("work.new.providerNotListed");
		case "unconfirmed": return t("work.new.providerUnconfirmed");
		default: return t("work.new.providerUnavailable");
	}
}

/** Direct choices first, then the next usable reset times. */
export function refusalRows(logins: ProviderLogin[], now: number) {
	return logins.map((login) => {
		const reset = login.limit?.resetsAtMs;
		return { login, pick: manualLogin(login), time: reset && reset > now ? reset : Number.MAX_SAFE_INTEGER };
	}).sort((a, b) => Number(!!b.pick) - Number(!!a.pick) || a.time - b.time);
}

export function loginReason(login: ProviderLogin, now: number) {
	switch (login.reason) {
		case "limit": {
			const reset = login.limit?.resetsAtMs;
			return reset && reset > now
				? t("work.new.providerUntil", { time: momentLabel(reset, now) })
				: t("work.new.providerFull");
		}
		case "paid": return t("work.new.providerPaid");
		case "unknown": return t("work.new.providerUnreadable");
		case "not_installed": return t("work.new.providerMissing");
		case "signed_out": return t("work.new.providerSignedOut");
		case "first_setup_open": return t("work.new.providerFirstSetup");
		case "unsupported": return t("work.new.providerUnsupported");
		default: return t("work.new.providerUnconfirmed");
	}
}

export function manualLogin(login: ProviderLogin) {
	const provider = PROVIDER_IDS.find((id) => id === login.providerId);
	const profile = parseAgentExecutionProfileV1(login.executionProfile);
	if (!provider || !profile || (profile.kind === "credential_reference" && !profile.credential_generation) ||
		!["paid", "unknown"].includes(login.reason)) return undefined;
	return { provider, profile };
}

export function startOnLogin(
	choices: NewAgentChoices,
	pick: NonNullable<ReturnType<typeof manualLogin>>,
): Omit<StartNewAgentRequest, "requestId" | "body" | "files"> {
	return {
		...choices, autoProvider: false, provider: pick.provider,
		workLevel: undefined, workLevelRoute: undefined, effort: null,
		accountChoice: "fixed", accountId: pick.profile.kind === "credential_reference" ? pick.profile.reference_id : null,
		manualLogin: pick.profile, permission: autoPermission(choices.permission),
	};
}
