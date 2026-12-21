import { t } from "@/lib/i18n";
import backendIdentity from "../../../cli/lib/control-plane-build-identity.json";
import { createDureBackendRequester } from "@/lib/ipc/dureBackend";
import type { Provider } from "@/types";
import { validCloudEnvironment } from "../../../cli/lib/contracts/agent-spawn-worktree.mjs";

// The saved ID is opaque. Its scope, when present, belongs to the ID.
interface CloudProvider {
	name: string;
	reviewIn: string;
	review(): string;
	checkoutRequired?(): string;
	environments?: { setup: string; settings: string };
	requiresProject?: boolean;
	writerCapability?: string;
	validId(id: string): boolean;
	failure(code: string): string | undefined;
}

const adapters: Partial<Record<Provider, CloudProvider>> = {
	antigravity: {
		name: "Antigravity Remote",
		reviewIn: "Antigravity",
		review: () => t("work.cloud.remoteReview"),
		checkoutRequired: () => t("work.cloud.remoteFolder"),
		requiresProject: true,
		writerCapability: "agent_spawn.cloud_antigravity.v1",
		validId: (id) => validCloudEnvironment("antigravity", id),
		failure(code) {
			switch (code) {
				case "cloud_remote_login":
					return t("work.cloud.remoteLogin");
				case "cloud_environment_invalid":
					return t("work.cloud.remoteId");
				case "cloud_remote_cli":
					return t("work.cloud.remoteInstall");
				case "cloud_owner_required":
					return t("work.cloud.remote.waiting_owner");
				case "agent_conversation_turn_unconfirmed":
					return t("work.cloud.remote.unconfirmed");
			}
		},
	},
	claude: {
		name: "Claude Cloud",
		review: () => t("work.cloud.claudeReview"),
		checkoutRequired: () => t("work.cloud.claudeCheckout"),
		reviewIn: "Claude",
		validId: () => false,
		failure(code) {
			switch (code) {
				case "cloud_claude_missing":
				case "cloud_claude_old":
					return t("work.cloud.claudeInstall");
				case "cloud_claude_checkout":
					return t("work.cloud.claudeCheckout");
				case "cloud_claude_github":
					return t("work.cloud.claudeGitHub");
				case "cloud_claude_trust":
					return t("work.cloud.claudeTrust");
				case "cloud_claude_login":
					return t("work.cloud.claudeLogin");
				case "agent_conversation_turn_unconfirmed":
					return t("work.cloud.claudeUnconfirmed");
			}
		},
	},
	codex: {
		name: "Codex Cloud",
		reviewIn: "Codex",
		review() {
			return t("work.cloud.review", {
				name: this.name,
				provider: this.reviewIn,
			});
		},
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
		environments: {
			setup: "https://chatgpt.com/cloud-environments/new",
			settings: "codex://settings",
		},
		validId: (id) => validCloudEnvironment("codex", id),
	},
};

export function cloudProvider(provider: Provider) {
	return adapters[provider];
}

// Readers still recognize an existing Run when this build cannot start one.
export function cloudWriter(
	provider: Provider,
	capabilities: readonly string[] = backendIdentity.identity.capabilities,
) {
	const adapter = cloudProvider(provider);
	if (
		adapter?.writerCapability &&
		!capabilities.includes(adapter.writerCapability)
	)
		return;
	return adapter;
}

export interface CloudPlace {
	kind: "cloud";
	environmentId?: string;
}

export function cloudProblem(
	provider: Provider,
	place: CloudPlace | undefined,
	fileCount: number,
	hasFolder: boolean,
	accountId?: string | null,
) {
	if (!place) return;
	const cloud = cloudProvider(provider);
	if (cloud?.requiresProject) {
		if (!accountId) return t("work.cloud.remoteLogin");
		if (!place.environmentId || !cloud.validId(place.environmentId))
			return t("work.cloud.remoteId");
	}
	if (
		!cloud ||
		(place.environmentId !== undefined && !cloud.validId(place.environmentId))
	)
		return t("work.cloud.invalidId");
	if (fileCount) return t("work.cloud.textOnly");
	if (!hasFolder) return cloud.checkoutRequired?.();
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
		const request = createDureBackendRequester({
			profileId: "local",
			invalidResponseCode: "agent_run_response_invalid",
			invalidResponseMessage: "ipc.dureRun.invalidResponse",
			backendChangedCode: "agent_run_backend_changed",
			backendChangedMessage: "ipc.dureBackend.generationChanged",
			requestFailedCode: "agent_run_transport_failed",
			requestFailedMessage: "ipc.dureRun.requestFailed",
		});
		const response = await request("agent_spawn.cloud_environments", {
			schemaVersion: 1,
			providerId: provider,
			referenceId,
			credentialGeneration,
		});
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
