import { t } from "@/lib/i18n";

/** "{account} is kept for {projects}.", with the system login by its name. */
export function accountKeptText(account: string, projects: readonly string[]): string {
	return t("settings.accountKeep.refusal", {
		account: account === "default" ? t("agents.account.defaultCli") : account,
		projects: projects.join(", "),
	});
}
