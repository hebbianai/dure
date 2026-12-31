import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import { forgetKeptOfRemovedProject, serverProjectFor } from "@/lib/team/keptOfProject";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";
import { useStore } from "@/store";
import type { Project } from "@/types";

const site: Project = { id: "site", name: "site", kind: "local", path: "/work/site", isRepo: true };
const checkout: Project = { ...site, id: "checkout", path: "/work/site-fix" };
const remote: Project = { ...site, id: "remote", kind: "ssh", sshHostId: "host" };

beforeEach(() => {
	invoke.mockReset();
	useStore.setState({ projects: [checkout, remote] });
});

describe("what is kept for a removed project (#4625)", () => {
	it("matches the agent on one profile only, excluding a local checkout at the same path", () => {
		const agent = agentFixture({ id: "writer", projectId: remote.id, runtimeBinding: {
			...managedBindingFixture(), source: "ssh", hostId: "host", backendProfileId: "stage",
			commandBridgeNonce: "bridge", createIdempotencyKey: "create",
		} });
		useStore.setState({ agents: [agent], projects: [site, remote] });
		expect(serverProjectFor("stage", "writer")).toBe(remote.path);
		expect(serverProjectFor("other", "writer")).toBeUndefined();
		useStore.setState({ agents: [agent, agent] });
		expect(serverProjectFor("stage", "writer")).toBeUndefined();
		useStore.setState({ agents: [{ ...agent, projectId: site.id }] });
		expect(serverProjectFor("stage", "writer")).toBeUndefined();
	});

	it("names the local checkouts that stay, which may share it", async () => {
		invoke.mockResolvedValue({ removed: 0, left: 0 });
		await expect(forgetKeptOfRemovedProject(site)).resolves.toBe(false);
		expect(invoke).toHaveBeenCalledWith("kept_values", {
			request: { do: "forgetProject", folder: "/work/site", others: ["/work/site-fix"] },
		});
	});

	it("tells that some may be left when one stays, and when none could be marked", async () => {
		invoke.mockResolvedValue({ removed: 1, left: 1 });
		await expect(forgetKeptOfRemovedProject(site)).resolves.toBe(true);
		invoke.mockRejectedValue({ code: "team_hosting_failed", because: "kept_store" });
		await expect(forgetKeptOfRemovedProject(site)).resolves.toBe(true);
	});

	it("never falls back to the same path here when the server is unknown", async () => {
		invoke.mockResolvedValue({ schemaVersion: 1, profiles: [] });
		await expect(forgetKeptOfRemovedProject(remote)).resolves.toBe(true);
		expect(invoke).not.toHaveBeenCalledWith("kept_values", expect.anything());
	});

	it("names only the chosen server profile and its other folders", async () => {
		useStore.setState({
			projects: [site, { ...remote, id: "other", path: "/work/shop" }, { ...remote, id: "third", sshHostId: "elsewhere" }],
			sshHosts: [{ id: "host", name: "Server", host: "backend.example.test", port: 22, user: "dure", auth: "auto" }],
		});
		invoke.mockResolvedValueOnce({ schemaVersion: 1, profiles: [testDureBackendProfile("stage", "ssh")] })
			.mockResolvedValueOnce({ removed: 1, left: 0 });
		await expect(forgetKeptOfRemovedProject(remote)).resolves.toBe(false);
		expect(invoke).toHaveBeenLastCalledWith("kept_values", {
			request: { do: "forgetProject", profile: "stage", folder: "/work/site", others: ["/work/shop"] },
		});
	});
});
