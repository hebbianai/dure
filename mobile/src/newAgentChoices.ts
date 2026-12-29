/** What New's sheets offer for how an agent runs, and what each choice sets. */
import policies from "../../cli/lib/provider-permissions.json";
import { PROVIDER_IDS, PROVIDERS } from "../../cli/lib/contracts/provider-catalog.mjs";
import { loginExpiryText, signedOutText } from "./accountSwitch";
import { t } from "./i18n";
import type { NewDraft, NewInput, NewOffer, NewPlace } from "./newAgent";
import { filterOfferAccounts } from "./newAgentProjectAccounts";

export type RunSetting = "provider" | "account" | "model" | "effort" | "permissions" | "reports";

export interface RunChoice {
	readonly label: string;
	readonly description?: string;
	readonly change: Partial<NewDraft>;
	/** The computer's other offers depend on it. */
	readonly reload?: true;
}

type Account = NewOffer["accounts"][number];

/** A setting left to the computer. */
export const inherit = (): string => t("new.inherited");

export const accountName = (account: Account): string =>
	account.executionProfile.kind === "provider_default" ? t("new.providerDefault") : account.label;

const policiesByProvider = new Map(Object.entries(policies));

/** The computer says it. One from before it did starts these without their switch. */
function approval(offer: NewOffer | undefined, provider: string | undefined) {
	const policy = provider && policiesByProvider.get(provider);
	return offer?.commandApproval ?? (offer && policy && "approvalCapability" in policy ? "does_not_ask" : undefined);
}

export function permissionLabel(value: NewInput["permissionOverride"], offer?: NewOffer, id = offer?.defaults?.providerId): string {
	const answer = approval(offer, id);
	if (value === "require_approvals" && answer !== undefined && answer !== "asks")
		return t("new.permission.providerRules");
	return value ? t(`new.permission.${value}`) : inherit();
}

function permissionDescription(offer: NewOffer | undefined, id: string | undefined) {
	if (!id) return undefined;
	const known = PROVIDER_IDS.find((provider) => provider === id);
	const agent = known
		? PROVIDERS[known].label
		: offer?.providers.find((provider) => provider.providerId === id)?.label ?? id;
	if (approval(offer, id) === "does_not_ask") return t("new.permission.withoutAsking", { agent });
	if (!offer?.commandApprovalInTerminal) return undefined;
	const sentence = t("new.permission.terminalOnly", { agent });
	return id === "oh-my-pi" ? `${sentence} ${t("new.permission.ohMyPiVersions")}` : sentence;
}

/** An account with what the person should know of it before the choice. */
function accountChoice(account: Account, providerId: string | undefined): string {
	const { availability } = account;
	const facts = availability === "signed_out"
		? [account.signedOut ? signedOutText(account.signedOut, providerId) : t("new.account.signed_out")]
		: [
				account.usage,
				availability && availability !== "unknown" ? t(`new.account.${availability}`) : undefined,
				loginExpiryText(account.loginExpiresAtMs),
			];
	return [accountName(account), ...facts].filter(Boolean).join(" · ");
}

export function runChoices(
	setting: RunSetting,
	offer: NewOffer | undefined,
	providerId: string | undefined,
	place: NewPlace = { kind: "no_project" },
): readonly RunChoice[] {
	switch (setting) {
		case "provider": {
			// Another provider has other accounts, models and efforts.
			const provided = (label: string, id: string | undefined): RunChoice => ({
				label,
				change: { providerId: id, executionProfile: undefined, autoAccount: undefined, model: undefined, effort: undefined },
				reload: true,
			});
			return [
				...(offer?.defaults.providerId ? [provided(inherit(), undefined)] : []),
				...(offer?.providers ?? []).map((each) => provided(each.label, each.providerId)),
			];
		}
		case "account": {
			const { accounts, inheritedAllowed } = filterOfferAccounts(offer, place);
			return [
				...(inheritedAllowed
					? [{ label: inherit(), change: { executionProfile: undefined, autoAccount: undefined }, reload: true as const }]
					: []),
				...accounts.map((account): RunChoice => ({
					label: accountChoice(account, providerId),
					change: { executionProfile: account.executionProfile, autoAccount: undefined },
					reload: true,
				})),
			];
		}
		case "model":
			return [
				{ label: inherit(), change: { model: undefined } },
				...(offer?.models ?? []).map(({ id, label }) => ({ label, change: { model: id } })),
			];
		case "effort":
			return [
				{ label: inherit(), change: { effort: undefined } },
				...(offer?.efforts ?? []).map((effort) => ({ label: effort, change: { effort } })),
			];
		case "permissions":
			return [
				{ label: inherit(), change: { permissionOverride: undefined } },
				...(offer?.permissions ?? []).map((each) => ({
					label: permissionLabel(each, offer, providerId),
					description: each === "require_approvals" ? permissionDescription(offer, providerId) : undefined,
					change: { permissionOverride: each },
				})),
			];
		case "reports":
			return [
				{ label: t("new.nobody"), change: { parentClaim: undefined } },
				...(offer?.agents ?? []).filter(({ current }) => current).map(({ agentId, name }) => ({
					label: name,
					change: { parentClaim: { agentId } },
				})),
			];
	}
}
