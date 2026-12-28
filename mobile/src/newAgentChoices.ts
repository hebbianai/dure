/** What New's sheets offer for how an agent runs, and what each choice sets. */
import { loginExpiryText, signedOutText } from "./accountSwitch";
import { t } from "./i18n";
import type { NewDraft, NewInput, NewOffer } from "./newAgent";

export type RunSetting = "provider" | "account" | "model" | "effort" | "permissions" | "reports";

export interface RunChoice {
	readonly label: string;
	readonly change: Partial<NewDraft>;
	/** The computer's other offers depend on it. */
	readonly reload?: true;
}

type Account = NewOffer["accounts"][number];

/** A setting left to the computer. */
export const inherit = (): string => t("new.inherited");

export const accountName = (account: Account): string =>
	account.executionProfile.kind === "provider_default" ? t("new.providerDefault") : account.label;

export const permissionLabel = (value: NewInput["permissionOverride"]): string =>
	value ? t(`new.permission.${value}`) : inherit();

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
): readonly RunChoice[] {
	switch (setting) {
		case "provider": {
			// Another provider has other accounts, models and efforts.
			const provided = (label: string, id: string | undefined): RunChoice => ({
				label,
				change: { providerId: id, executionProfile: undefined, model: undefined, effort: undefined },
				reload: true,
			});
			return [
				...(offer?.defaults.providerId ? [provided(inherit(), undefined)] : []),
				...(offer?.providers ?? []).map((each) => provided(each.label, each.providerId)),
			];
		}
		case "account":
			return [
				{ label: inherit(), change: { executionProfile: undefined }, reload: true },
				...(offer?.accounts ?? []).map((account): RunChoice => ({
					label: accountChoice(account, providerId),
					change: { executionProfile: account.executionProfile },
					reload: true,
				})),
			];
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
					label: permissionLabel(each),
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
