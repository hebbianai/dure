import { describe, expect, it } from "vitest";
import {
	captureSshHostRemovalScope,
	matchesSshHostRemovalScope,
} from "@/lib/agents/sshHostRemovalScope";
import { agentFixture } from "@/test/agentFixtures";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";
import type { Project, SshHostConfig } from "@/types";

const host: SshHostConfig = {
	id: "host-1",
	name: "Remote",
	host: "remote.test",
	port: 22,
	user: "agent",
	auth: "password",
	secretId: "secret-1",
};
const project: Project = {
	id: "project-1",
	name: "Remote",
	path: "/repo",
	kind: "ssh",
	sshHostId: host.id,
	isRepo: true,
};
const agent = agentFixture({ projectId: project.id, sessionKind: "ssh" });

describe("SSH host removal scope", () => {
	it("matches the exact prepared scope", () => {
		const state = { sshHosts: [host], projects: [project], agents: [agent] };
		const scope = captureSshHostRemovalScope(host.id, state);

		expect(matchesSshHostRemovalScope(scope, state)).toBe(true);
	});

	it("rejects a project added to the host after preparation", () => {
		const state = { sshHosts: [host], projects: [project], agents: [agent] };
		const scope = captureSshHostRemovalScope(host.id, state);
		const added = { ...project, id: "project-2", path: "/other" };

		expect(
			matchesSshHostRemovalScope(scope, {
				...state,
				projects: [project, added],
			}),
		).toBe(false);
	});

	it("rejects an Agent added to or replaced within the prepared projects", () => {
		const state = { sshHosts: [host], projects: [project], agents: [agent] };
		const scope = captureSshHostRemovalScope(host.id, state);
		const added = agentFixture({
			id: "agent-2",
			projectId: project.id,
			sessionKind: "ssh",
		});
		const replacement = { ...agent, sessionId: "session-replacement" };

		expect(
			matchesSshHostRemovalScope(scope, {
				...state,
				agents: [agent, added],
			}),
		).toBe(false);
		expect(
			matchesSshHostRemovalScope(scope, {
				...state,
				agents: [replacement],
			}),
		).toBe(false);
	});

	it("rejects a host replacement", () => {
		const state = { sshHosts: [host], projects: [project], agents: [agent] };
		const scope = captureSshHostRemovalScope(host.id, state);

		expect(
			matchesSshHostRemovalScope(scope, {
				...state,
				sshHosts: [{ ...host, secretId: "secret-2" }],
			}),
		).toBe(false);
	});
});

describe("SSH host removal scope of Chat agents without a project here", () => {
	const other: SshHostConfig = { ...host, id: "host-2", name: "Other", host: "other.test" };
	const profileOf = (id: string, on: SshHostConfig, appHostId?: string) =>
		testDureBackendProfile(id, "ssh", {
			target: {
				source: "ssh",
				hostId: id,
				...(appHostId === undefined ? {} : { appHostId }),
				remote: { host: on.host, port: on.port, user: on.user },
			},
		});
	const profiles = [
		testDureBackendProfile("local", "local"),
		profileOf("build", host, host.id),
		profileOf("office", other, other.id),
	];
	const chat = (id: string, backendProfileId: string, projectId = id) =>
		agentFixture({
			id,
			projectId,
			worktreePath: `/srv/${id}`,
			branch: "",
			sessionId: id,
			sessionKind: "ssh",
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId,
				interactionSessionId: `interaction-${id}`,
			},
		});
	const ownFolder = chat("own-folder", "build");
	const notAdded = chat("not-added", "build", "project-never-added");
	const elsewhere = chat("elsewhere", "office");
	const unknown = chat("unknown", "nobody-knows");
	const here = chat("here", "local");
	const state = {
		sshHosts: [host, other],
		projects: [project],
		agents: [agent, ownFolder, notAdded, elsewhere, unknown, here],
	};
	const ids = (hostId: string, catalog = profiles, from = state) =>
		captureSshHostRemovalScope(hostId, from, catalog).agents.map(({ id }) => id);

	it("takes one in a folder of its own and one whose project isn't added, by the server their profile reaches", () => {
		expect(ids(host.id)).toEqual([agent.id, ownFolder.id, notAdded.id]);
	});

	it("tells two servers with one profile each apart", () => {
		expect(ids(other.id)).toEqual([elsewhere.id]);
	});

	it("never takes a profile's ID for a server's", () => {
		// Each profile is called what the other server is.
		const crossed = [
			profileOf(other.id, host, host.id),
			profileOf(host.id, other, other.id),
		];
		const onHost = chat("on-host", other.id);
		const onOther = chat("on-other", host.id);
		const from = { ...state, agents: [onHost, onOther] };
		expect(ids(host.id, crossed, from)).toEqual([onHost.id]);
		expect(ids(other.id, crossed, from)).toEqual([onOther.id]);
	});

	it("takes one whose profile was pinned for the server at its earlier address, whoever has that address now", () => {
		const earlier = { ...host, port: 2200 };
		const moved = profileOf("build", earlier, host.id);
		expect(ids(host.id, [moved])).toEqual([agent.id, ownFolder.id, notAdded.id]);

		const successor = { ...earlier, id: "host-successor" };
		const from = { ...state, sshHosts: [host, other, successor] };
		expect(ids(host.id, [moved], from)).toEqual([
			agent.id,
			ownFolder.id,
			notAdded.id,
		]);
		expect(ids(successor.id, [moved], from)).toEqual([]);
	});

	it("takes those of every profile that is the server's, pinned for it or reached by its address", () => {
		const catalog = [
			profileOf("build", { ...host, port: 2200 }, host.id),
			profileOf("old", host),
		];
		const from = { ...state, agents: [ownFolder, chat("on-old", "old")] };
		expect(ids(host.id, catalog, from)).toEqual([ownFolder.id, "on-old"]);
	});

	it("leaves one whose profile resolves to no server", () => {
		// No profile is listed.
		expect(ids(host.id, [])).toEqual([agent.id]);
		// Pinned for a server that is gone.
		expect(ids(host.id, [profileOf("build", host, "host-gone")])).toEqual([
			agent.id,
		]);
		// Pinned for none, at an address two servers have.
		const twin = { ...host, id: "host-twin" };
		expect(
			ids(host.id, [profileOf("build", host)], {
				...state,
				sshHosts: [host, twin],
			}),
		).toEqual([agent.id]);
	});

	it("leaves one whose project here is on another server", () => {
		const elsewhereProject = { ...project, id: "project-2", sshHostId: other.id };
		expect(
			ids(host.id, profiles, {
				...state,
				projects: [project, elsewhereProject],
				agents: [chat("in-project", "build", elsewhereProject.id)],
			}),
		).toEqual([]);
	});

	it("refuses one that came since the profiles were left unread, and none this computer or a project places", () => {
		const placed = { ...state, agents: [agent, here] };
		const scope = captureSshHostRemovalScope(host.id, placed);
		const withLate = (late: typeof agent) =>
			matchesSshHostRemovalScope(scope, {
				...placed,
				agents: [...placed.agents, late],
			});

		expect(matchesSshHostRemovalScope(scope, placed)).toBe(true);
		expect(withLate(ownFolder)).toBe(false);
		expect(withLate(chat("here-too", "local"))).toBe(true);
	});

	it("matches while the same ones are there, and refuses one that came since", () => {
		const scope = captureSshHostRemovalScope(host.id, state, profiles);

		expect(matchesSshHostRemovalScope(scope, state)).toBe(true);
		expect(
			matchesSshHostRemovalScope(scope, {
				...state,
				agents: [...state.agents, chat("came-since", "build")],
			}),
		).toBe(false);
		expect(
			matchesSshHostRemovalScope(scope, {
				...state,
				agents: [...state.agents, chat("came-elsewhere", "office")],
			}),
		).toBe(true);
	});
});
