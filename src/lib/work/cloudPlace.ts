import { resolveProjectBackend } from "@/lib/agents/projectBackend";
import { createRunRequester } from "@/lib/ipc/dureAgentRun";
import type { Provider } from "@/types";
import { t } from "@/lib/i18n";

// The saved ID is opaque. Its scope, when present, belongs to the ID.
interface CloudProvider {
	name: string;
	reviewIn: string;
	setup: string;
	settings: string;
	validId(id: string): boolean;
	failure(code: string): string | undefined;
}

const adapters: Partial<Record<Provider, CloudProvider>> = {
	codex: {
		name: "Codex Cloud",
		reviewIn: "Codex",
		failure(code) {
			const vars = {
				name: this.name,
				provider: this.reviewIn,
				version: "0.179.0",
			};
			switch (code) {
				case "cloud_cli_old":
					return t("work.cloud.update", vars);
				case "cloud_cli_missing":
					return t("work.cloud.install", vars);
				case "cloud_sign_in":
					return t("work.cloud.signIn", vars);
				case "cloud_environment_unavailable":
					return t("work.cloud.publish", vars);
				case "cloud_not_resumable":
					return t("work.cloud.notResumable", vars);
			}
		},
		setup: "https://chatgpt.com/cloud-environments/new",
		settings: "codex://settings",
		validId: (id: string) =>
			typeof id === "string" &&
			id.length <= 256 &&
			/^(?:[a-zA-Z0-9][a-zA-Z0-9_-]*~)?asenvcfg_[a-zA-Z0-9][a-zA-Z0-9_-]*$/.test(
				id,
			) &&
			!/(?:^|~)asenvcfg_base$/.test(id),
	},
};

export function cloudProvider(provider: Provider) {
	return adapters[provider];
}

export interface CloudPlace {
	kind: "cloud";
	environmentId?: string;
}

export function cloudProblem(
	provider: Provider,
	place: CloudPlace | undefined,
	fileCount: number,
) {
	if (!place) return;
	const cloud = cloudProvider(provider);
	if (
		!cloud ||
		(place.environmentId !== undefined && !cloud.validId(place.environmentId))
	)
		return t("work.cloud.invalidId");
	if (fileCount) return t("work.cloud.textOnly");
}

export function sameCloudPlace(value: unknown, place?: CloudPlace) {
	const actual = value as Partial<CloudPlace> | null;
	if (!place) return actual?.kind !== "cloud";
	return (
		actual?.kind === "cloud" && actual.environmentId === place.environmentId
	);
}

export interface RecentEnvironment {
	id: string;
	project: string;
	at: number;
}

/** Optional local history. A backend without this read still accepts pasted IDs. */
export async function recentCloudEnvironments(
	provider: Provider,
	referenceId: string,
	credentialGeneration: string,
): Promise<RecentEnvironment[]> {
	try {
		const route = await resolveProjectBackend({ kind: "local" });
		if (!route) return [];
		const response = await createRunRequester()(
			"agent_spawn.cloud_environments",
			{
				schemaVersion: 1,
				providerId: provider,
				referenceId,
				credentialGeneration,
			},
			{ kind: "exact", authority: route },
		);
		const entries = response.result.environments;
		if (!Array.isArray(entries)) return [];
		return entries
			.slice(0, 10)
			.filter(
				(entry) =>
					entry &&
					typeof entry.id === "string" &&
					cloudProvider(provider)?.validId(entry.id) &&
					typeof entry.project === "string" &&
					Number.isSafeInteger(entry.at) &&
					Number.isFinite(new Date(entry.at).getTime()),
			);
	} catch {
		return [];
	}
}
