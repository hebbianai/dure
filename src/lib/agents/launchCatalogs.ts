import { catalogAllowsCustomModel, catalogModelMenu, providerCatalogFailureReason, type ObservedProviderCatalogV1 } from "./providerModels";
import { accountOfLoginId, loginDirectoryAmong } from "./registeredLoginAccounts";
import { providerAccountDirectoryName } from "./providers";
import { registryLoginChoices } from "./agentAccountChoices";
import { splitQuotaGroups, type LaunchModel, type LaunchUsage, type WorkLevel } from "./launchMenu";
import type { WorkCatalogGroup } from "./workLevelChoices";
import type { CatalogLogin, WorkCatalogRead } from "./workLevelSuggestions";
import { t } from "@/lib/i18n";
import { createAccountRecoveryClient } from "@/lib/ipc/dureAccountRecovery";
import { accountLoginIdentity } from "@/lib/ipc/system";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { readProviderCatalog } from "@/lib/ipc/providerCatalog";
import type { RegisteredLoginUsage } from "@/lib/usage/registeredLoginUsage";
import { limitsByGroup, registeredLoginMeter } from "@/lib/usage/accountUsageMeter";
import { separateLimitView } from "@/lib/usage/usageLabels";
import { PROVIDERS, type Provider, type AccountProfile } from "@/types";

export interface LaunchCatalog {
	provider: Provider;
	accountName: string;
	read: WorkCatalogRead;
	catalog?: ObservedProviderCatalogV1;
	failure?: ReturnType<typeof providerCatalogFailureReason>;
}

/** A server's credential directory must come from that server's registry.
 * Never borrow a similarly named local account or probe a different login. */
export async function readLaunchCatalogs(
	routeAuthority: DureBackendRouteAuthorityV1, provider: Provider, accounts: readonly AccountProfile[],
): Promise<LaunchCatalog[]> {
	const local = routeAuthority.target.source === "local";
	const own = local ? accounts.filter((a) => a.provider === provider) : [];
	const recovery = await createAccountRecoveryClient(routeAuthority.profileId)
		.get(provider, routeAuthority, { observeLogins: true }).catch(() => undefined);
	const choices = recovery && registryLoginChoices(provider, recovery, own);
	const profiles = recovery?.profiles.filter((p) => p.providerId === provider) ?? [];
	const logins = profiles.map(({ referenceId, credentialGeneration }) => {
		const app = accountOfLoginId(own, referenceId);
		const name = choices?.choices.find((a) => a.id === choices.choiceOf(referenceId));
		return { referenceId, credentialGeneration, app,
			accountName: app?.name ?? (name?.unnamed ? undefined : name?.name) ?? t("work.new.defaultAccount") };
	});
	const targets = [
		...logins,
		...own.filter((a) => !logins.some((l) => l.app === a))
			.map((app) => ({ referenceId: app.id, credentialGeneration: null, app, accountName: app.name })),
	];
	if (!PROVIDERS[provider].accountsThroughDure || !targets.length) {
		return Promise.all([...targets, { referenceId: null, credentialGeneration: null, app: undefined,
			accountName: t("work.new.defaultAccount") }].map(read));
	}
	return Promise.all(targets.map(read));

	async function read({ referenceId, credentialGeneration, app, accountName }: {
		referenceId: string | null; credentialGeneration: string | null; app?: AccountProfile; accountName: string;
	}): Promise<LaunchCatalog> {
		const directory = app?.dir;
		const login: CatalogLogin = {
			providerId: provider, routeAuthority, referenceId, credentialGeneration, directory, recovery, current: true,
		};
		const failed = { provider, accountName, read: { login, result: { state: "failed" } } } as const;
		try {
			const leaf = app ? providerAccountDirectoryName(app) :
				referenceId ? loginDirectoryAmong(provider, referenceId, profiles) : undefined;
			if (referenceId && !leaf) return failed;
			const [catalog, identity] = await Promise.all([
				readProviderCatalog({ authority: routeAuthority, providerId: provider,
					...(referenceId && leaf ? { credentialProfile: { referenceId, profileDirectoryName: leaf } } : {}) }),
				local && (!referenceId || directory) ? accountLoginIdentity(provider, directory).catch(() => undefined) : undefined,
			]);
			const observed = identity ? { ...login, localIdentity: { providerId: provider, directory, status: identity.status } } : login;
			return { provider, accountName, catalog, read: { login: observed,
				result: { state: "answered", observed, workLevels: catalog.workLevels } } };
		} catch (error) {
			return { ...failed, failure: providerCatalogFailureReason(error) };
		}
	}
}

export function launchCatalogGroups(
	entry: LaunchCatalog, level: WorkLevel | undefined, now: number, terminal: boolean, onSignIn?: () => void,
): WorkCatalogGroup[] {
	const { provider, accountName, catalog, failure, read: { login } } = entry;
	const suggestion = level && catalog?.workLevels?.state === "ready" ? catalog.workLevels.levels[level] : [];
	const models = catalog?.models ?? [];
	const options = catalogModelMenu(provider, models, terminal ? undefined : catalog?.chatRuntimeVersion).options;
	const group: WorkCatalogGroup = {
		providerId: provider, label: PROVIDERS[provider].label,
		catalogIssue: failure === "version_unsupported" ? { failure, allowCustomModel: catalogAllowsCustomModel(provider, failure) }
			: failure === "not_signed_in" && onSignIn ? { failure, onSignIn } : undefined,
		models: options.map((row, index) => {
			const model = models[index];
			const effort = suggestion.find((s) => s.providerId === provider && s.model === row.value)?.effort;
			const range = effort?.kind === "auto" && typeof effort.low === "string" && typeof effort.high === "string"
				? { kind: "auto" as const, low: effort.low, high: effort.high } : undefined;
			const efforts = model.supportsEffort ? model.supportedEffortLevels : [];
			return { ...row, efforts, suggestedEffort: effort, auto: range,
				unavailableReason: row.unavailableReason ?? (level && !efforts.length ? t("work.new.providerUnavailable") : undefined) };
		}),
	};
	if (level) return [group];
	const usage = login.credentialGeneration ? login.recovery?.logins?.get(login.credentialGeneration)?.usage : undefined;
	return catalogUsageGroups(group, usage, accountName, now);
}

/** Use the same group windows as the ring. Never apply a different
 * group's balance to an unknown model or an expired reading. */
export function catalogUsageGroups<Model extends LaunchModel>(
	group: { providerId: string; label: string; models: readonly Model[]; catalogIssue?: WorkCatalogGroup["catalogIssue"] },
	usage: RegisteredLoginUsage | null | undefined, accountName: string, now: number,
) {
	const { usage: balance, readings } = modelQuotaReadings(usage, accountName, now);
	if (!readings || group.catalogIssue) return [{ ...group, usage: balance }];
	return splitQuotaGroups(group, readings);
}

export function modelQuotaReadings(usage: RegisteredLoginUsage | null | undefined, accountName: string, now: number) {
	const meter = registeredLoginMeter(usage ?? null, now / 1000, null);
	const balance = (pct?: number | null, fullUntilMs?: number): LaunchUsage => ({
		accountName, leftPercent: pct == null ? undefined : Math.round(100 - pct), fullUntilMs,
	});
	const total = balance(meter?.pct, meter?.full?.resetsAtMs ?? undefined);
	if (!usage || !meter) return { usage: total };
	const names = [...new Set([...usage.quotaGroups, ...usage.groupWindows.map((row) => row.group)])];
	if (!names.length) return { usage: total };
	const limits = limitsByGroup(meter);
	const readings = names.map((name) => {
		const limit = limits.find((row) => row.group === name);
		const reading = limit && separateLimitView(limit, name);
		return { quotaGroup: name, label: reading?.name, usage: balance(reading?.pct,
			(reading?.pct ?? 0) >= 100 ? limit?.resetsAtMs ?? undefined : undefined) };
	});
	return { usage: total, readings };
}
