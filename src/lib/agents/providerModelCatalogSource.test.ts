import { describe, expect, it, vi } from "vitest";
import {
	providerCatalogSource,
	agentProviderCatalogSource,
} from "./providerModelCatalogSource";
import { readProviderCatalog } from "@/lib/ipc/providerCatalog";
import { agentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

vi.mock("@/lib/ipc/providerCatalog", () => ({
	readProviderCatalog: vi.fn().mockResolvedValue({ models: [] }),
}));

describe("provider catalog scope", () => {
	it("queries the selected backend and credential without sending local paths", async () => {
		const source = providerCatalogSource("codex", "remote-1", {
			id: "acc-work",
			provider: "codex",
			name: "Work",
			dir: "/local/accounts/codex-work",
		});
		await source.load();
		expect(readProviderCatalog).toHaveBeenLastCalledWith({
			providerId: "codex",
			profileId: "remote-1",
			credentialProfile: {
				referenceId: "acc-work",
				profileDirectoryName: "codex-work",
			},
		});
	});
	it("does not silently query default credentials when a named account is unavailable", async () => {
		const agent = {
			id: "agent-a",
			provider: "codex",
			projectId: "project-a",
			executionProfile: {
				kind: "credential_reference",
				reference_id: "missing",
				credential_generation: "generation-1",
			},
			runtimeBinding: {
				runtime: "hmux_managed_v1",
				source: "local",
				backendProfileId: "local",
			},
		} as Agent;
		await expect(
			agentProviderCatalogSource(
				agent,
				{
					id: "project-a",
					kind: "local",
					name: "A",
					path: "/repo",
					isRepo: true,
				},
				[],
			).load(),
		).rejects.toThrow("scope_unavailable");
	});
	it("reads the models of the account a login registered under its folder's name is (#3930)", async () => {
		const work = {
			id: "acc-work",
			provider: "codex" as const,
			name: "Work",
			dir: "/local/accounts/codex-work",
		};
		const on = (backendProfileId: string, kind: "local" | "ssh") =>
			agentProviderCatalogSource(
				{
					id: "agent-a",
					provider: "codex",
					projectId: "project-a",
					executionProfile: {
						kind: "credential_reference",
						reference_id: "codex-work",
						credential_generation: "generation-1",
					},
					runtimeBinding: {
						runtime: "hmux_managed_v1",
						source: kind,
						hostId: kind === "ssh" ? "host-1" : "local",
						backendProfileId,
					},
				} as Agent,
				{
					id: "project-a",
					kind,
					name: "A",
					path: "/repo",
					isRepo: true,
					...(kind === "ssh" ? { sshHostId: "host-1" } : {}),
				},
				[work],
			).load();
		await on("local", "local");
		expect(readProviderCatalog).toHaveBeenLastCalledWith({
			providerId: "codex",
			profileId: "local",
			credentialProfile: {
				referenceId: "acc-work",
				profileDirectoryName: "codex-work",
			},
		});
		// A remote backend's folder of that name is another login.
		await expect(on("remote-1", "ssh")).rejects.toThrow("scope_unavailable");
	});
	it("matches a folderless Chat's login by folder only on the local backend", async () => {
		const work = {
			id: "acc-work",
			provider: "codex" as const,
			name: "Work",
			dir: "/local/accounts/codex-work",
		};
		const on = (backendProfileId: string) =>
			agentProviderCatalogSource(
				agentFixture({
					projectId: "agent-1",
					interactionProfile: {
						schemaVersion: 1,
						kind: "structured_protocol",
						backendProfileId,
						interactionSessionId: "interaction-1",
					},
					executionProfile: {
						kind: "credential_reference",
						reference_id: "codex-work",
						credential_generation: "generation-1",
					},
				}),
				undefined,
				[work],
			).load();
		vi.mocked(readProviderCatalog).mockClear();
		await expect(on("ssh-dev")).rejects.toThrow("provider_catalog_scope_unavailable");
		expect(readProviderCatalog).not.toHaveBeenCalled();
		await on("local");
		expect(readProviderCatalog).toHaveBeenCalledExactlyOnceWith({
			providerId: "codex",
			profileId: "local",
			credentialProfile: {
				referenceId: work.id,
				profileDirectoryName: "codex-work",
			},
		});
	});

	it("reports malformed account paths on open without crashing pane rendering", async () => {
		const source = providerCatalogSource("codex", "local", {
			id: "acc-bad",
			provider: "codex",
			name: "Bad",
			dir: "/unsafe",
		});
		await expect(source.load()).rejects.toThrow("untrusted");
	});
});
