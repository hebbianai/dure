import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import {
	canShowWorkRowHoverCard,
	formatWorkRowRepository,
	resolveWorkRowHoverInfo,
} from "@/lib/work/workRowHoverInfo";
import { agentFixture } from "@/test/agentFixtures";
import type { Project } from "@/types";

const localProject: Project = {
	id: "proj-dure",
	name: "dure",
	path: "/work/dure",
	kind: "local",
	isRepo: true,
	repositoryKey: "github.com/hebbianai/dure",
};

const sshProject: Project = {
	id: "proj-remote",
	name: "dure",
	path: "/srv/dure",
	kind: "ssh",
	sshHostId: "host-build",
	isRepo: true,
	repositoryKey: "gitlab.example.com/team/platform/dure",
};

const folderProject: Project = {
	id: "proj-notes",
	name: "design-notes",
	path: "/work/design-notes",
	kind: "local",
	isRepo: false,
};

describe("formatWorkRowRepository", () => {
	it("strips the leading host from repositoryKey and falls back to project name", () => {
		expect(formatWorkRowRepository(localProject)).toBe("hebbianai/dure");
		expect(formatWorkRowRepository(sshProject)).toBe("team/platform/dure");
		expect(formatWorkRowRepository(folderProject)).toBe("design-notes");
		expect(formatWorkRowRepository(undefined)).toBeUndefined();
	});
});

describe("canShowWorkRowHoverCard", () => {
	it("offers a card for a waiting child on a server even with a short name", () => {
		expect(canShowWorkRowHoverCard({ child: { profile: "host-build" } }, "Review")).toBe(true);
	});

	it("shows for any agent row, any remote direct row, or a long direct-only title", () => {
		const agent = agentFixture({ id: "a1", projectId: localProject.id });
		expect(canShowWorkRowHoverCard({ agent: { app: agent } }, "short")).toBe(true);
		expect(
			canShowWorkRowHoverCard(
				{ direct: { source: { profile: "ssh-1" } } },
				"short",
			),
		).toBe(true);
		expect(
			canShowWorkRowHoverCard(
				{ direct: { source: { profile: "local" } } },
				"short",
			),
		).toBe(false);
		expect(
			canShowWorkRowHoverCard(
				{ direct: { source: { profile: "local" } } },
				"Investigate a very long conversation title that truncates",
			),
		).toBe(true);
	});
});

describe("resolveWorkRowHoverInfo", () => {
	it("names the server of a child with no agent or conversation yet", () => {
		const info = resolveWorkRowHoverInfo({
			row: { child: { profile: "host-build" } }, title: "Review", projects: [],
			sshHosts: [{ id: "host-build", name: "Build Box" }], launchPresentations: {},
		});
		expect(info.environment).toEqual({ kind: "server", label: "Build Box" });
	});

	it("says what an agent this app doesn't list runs on, and for which project, once its backend does (#3622)", () => {
		const row = (party: object) => ({
			direct: { source: { profile: "local" }, with: [{ principal: "prn", kind: "agent" as const, ...party }] },
		});
		const info = (party: object) => resolveWorkRowHoverInfo({
			row: row(party), title: "Review", projects: [localProject], sshHosts: [], launchPresentations: {},
		});
		const told = { here: false, provider: "codex" as const, project: "storefront" };
		expect(canShowWorkRowHoverCard(row(told), "Review")).toBe(true);
		expect(info(told)).toEqual({ title: "Review", repository: "storefront", provider: { id: "codex", label: "Codex" } });
		// An older backend.
		expect(canShowWorkRowHoverCard(row({ here: false }), "Review")).toBe(false);
		expect(info({ here: false })).toEqual({ title: "Review" });
	});

	it("resolves repository, branch, local environment, and humanized model for a matching backend", () => {
		const agent = agentFixture({
			id: "agent-1",
			provider: "claude",
			projectId: localProject.id,
			branch: "feat/work-row-hover-card",
		});
		const info = resolveWorkRowHoverInfo({
			row: { agent: { app: agent } },
			title: "Work sidebar hover summary card",
			projects: [localProject],
			sshHosts: [],
			launchPresentations: {
				"agent-1": {
					routeAuthority: { profileId: "local" },
					launchSelection: { model: "claude-opus-4-6" },
				},
			},
		});
		expect(info).toEqual({
			title: "Work sidebar hover summary card",
			repository: "hebbianai/dure",
			branch: "feat/work-row-hover-card",
			environment: { kind: "local", label: t("common.backend.thisComputer") },
			provider: { id: "claude", label: "Claude Code", model: "Opus 4.6" },
		});
	});

	it("ignores a cached model recorded under a different backend profile", () => {
		const agent = agentFixture({
			id: "agent-1",
			provider: "claude",
			projectId: localProject.id,
			branch: "main",
		});
		const info = resolveWorkRowHoverInfo({
			row: { agent: { app: agent } },
			title: "Local agent",
			projects: [localProject],
			sshHosts: [],
			launchPresentations: {
				"agent-1": {
					routeAuthority: { profileId: "ssh:host-build" },
					launchSelection: { model: "claude-opus-4-6" },
				},
			},
		});
		expect(info.provider).toEqual({ id: "claude", label: "Claude Code" });
	});

	it("resolves SSH host name for remote agents and cloud provider name for cloud sessions", () => {
		const sshAgent = agentFixture({
			id: "agent-ssh",
			provider: "codex",
			projectId: sshProject.id,
			sessionKind: "ssh",
			branch: "fix/remote-sync",
		});
		const sshInfo = resolveWorkRowHoverInfo({
			row: { agent: { app: sshAgent } },
			title: "Remote sync fix",
			projects: [sshProject],
			sshHosts: [{ id: "host-build", name: "Build Box" }],
			launchPresentations: {},
		});
		expect(sshInfo.repository).toBe("team/platform/dure");
		expect(sshInfo.branch).toBe("fix/remote-sync");
		expect(sshInfo.environment).toEqual({ kind: "server", label: "Build Box" });
		expect(sshInfo.provider).toEqual({ id: "codex", label: "Codex" });

		const cloudInfo = resolveWorkRowHoverInfo({
			row: {
				agent: {
					app: agentFixture({ id: "agent-cloud", provider: "codex", projectId: localProject.id, branch: "cloud/audit" }),
				},
			},
			title: "Cloud audit run",
			projects: [localProject],
			sshHosts: [],
			launchPresentations: {},
			observedPlace: "cloud",
		});
		expect(cloudInfo.environment).toEqual({ kind: "cloud", label: "Codex Cloud" });
	});

	it("names the agent's account by its label, the provider's own login as Default, and none it can't name (#3901)", () => {
		const account = (patch: Parameters<typeof agentFixture>[0]) =>
			resolveWorkRowHoverInfo({
				row: { agent: { app: agentFixture({ id: "agent-1", provider: "claude", projectId: localProject.id, ...patch }) } },
				title: "Agent",
				projects: [localProject],
				sshHosts: [],
				launchPresentations: {},
				accountLabel: (referenceId) => (referenceId === "claude-work" ? "Work" : referenceId),
			}).account;
		// The label of the login the agent runs on, never the ID that names its folder.
		expect(account({ credentialId: "claude-work" })).toBe("Work");
		expect(account({ executionProfile: { kind: "provider_default" } })).toBe(t("common.default"));
		// An agent that recorded neither says nothing: unknown is not Default.
		expect(account({})).toBeUndefined();
	});

	it("omits branch for non-git folders and resolves remote direct-only rows", () => {
		const folderAgent = agentFixture({
			id: "agent-folder",
			provider: "gemini",
			projectId: folderProject.id,
			branch: "",
		});
		const folderInfo = resolveWorkRowHoverInfo({
			row: { agent: { app: folderAgent } },
			title: "Notes review",
			projects: [folderProject],
			sshHosts: [],
			launchPresentations: {},
		});
		expect(folderInfo.repository).toBe("design-notes");
		expect(folderInfo.branch).toBeUndefined();

		const remoteDirect = resolveWorkRowHoverInfo({
			row: { direct: { source: { profile: "host-build" } } },
			title: "Remote teammate",
			projects: [],
			sshHosts: [{ id: "host-build", name: "Build Box" }],
			launchPresentations: {},
		});
		expect(remoteDirect).toEqual({
			title: "Remote teammate",
			environment: { kind: "server", label: "Build Box" },
		});
	});
});
