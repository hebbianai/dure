import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	accountsToShare,
	readAccountsToShare,
} from "@/lib/agents/accountConversationSharing";
import { t } from "@/lib/i18n";
import type { OwnConversations } from "@/lib/ipc/dureAccountRecovery";
import { useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { AccountProfile, Project } from "@/types";

/** `login` is what the IDs of one account folder have in common. */
const own = (
	referenceId: string,
	staysBehind = 0,
	login = referenceId,
): OwnConversations => ({
	profile: {
		schemaVersion: 1,
		providerId: "antigravity",
		referenceId,
		credentialGeneration: `generation-${login}`,
	},
	keptFolder: `~/kept/${login}`,
	staysBehind,
});

const started = agentFixture({
	id: "agent-agy",
	provider: "antigravity",
	projectId: "project-1",
	conversationId: "conversation-1",
	runtimeBinding: { ...managedBindingFixture(), credentialId: "home" },
});

describe("which accounts a switch changes (#2046)", () => {
	const get = vi.fn();
	const client = vi.fn(() => ({ get }) as never);
	const registry = (ownConversations: OwnConversations[] | null) => ({
		ownConversations,
		profiles: (ownConversations ?? []).map(({ profile }) => profile),
		policy: null,
	});
	const read = async (
		agent = started,
		target: string | null = "work",
		refused?: boolean,
	) =>
		(await readAccountsToShare(agent, target, { client, refused })).map(
			({ accountId }) => accountId,
		);

	beforeEach(() => {
		get
			.mockReset()
			.mockResolvedValue(registry([own("home", 2), own("work"), own("other")]));
		client.mockClear();
		useStore.setState({
			agents: [started],
			accounts: [],
			projects: [
				{ id: "project-1", path: "/work/app", kind: "local" } as Project,
			],
			sessionAgentRuntimeState: {},
		});
	});

	it("names the account it leaves and the one it moves to, and no other", () => {
		const all = [own("other"), own("work"), own("home", 2)];
		expect(accountsToShare(all, "home", "work")).toEqual([
			{ accountId: "home", keptFolder: "~/kept/home", staysBehind: 2 },
			{ accountId: "work", keptFolder: "~/kept/work", staysBehind: 0 },
		]);
		expect(accountsToShare(all, null, null)).toEqual([]);
		expect(accountsToShare([], "home", "work")).toEqual([]);
	});

	// A sign-in registers a folder under its name, and the app under its own ID
	// only once it used the account.
	it.each([
		["neither", []],
		["only the one in use", [own("acc-home", 2, "home")]],
		["both", [own("acc-home", 2, "home"), own("acc-work", 0, "work")]],
	])("finds each login by its folder when the app registered %s", async (_, app) => {
		const account = (name: string): AccountProfile => ({
			id: `acc-${name}`,
			provider: "antigravity",
			name,
			dir: `/home/me/.dure/accounts/antigravity-${name}`,
		});
		useStore.setState({ accounts: [account("home"), account("work")] });
		get.mockResolvedValue(
			registry([
				own("antigravity-home", 2, "home"),
				own("antigravity-work", 0, "work"),
				...app,
			]),
		);
		const agent = {
			...started,
			runtimeBinding: { ...managedBindingFixture(), credentialId: "acc-home" },
		};
		expect(await readAccountsToShare(agent, "acc-work", { client })).toEqual([
			{ accountId: "acc-home", keptFolder: "~/kept/home", staysBehind: 2 },
			{ accountId: "acc-work", keptFolder: "~/kept/work", staysBehind: 0 },
		]);
		// The same login under its other ID is no move.
		expect(await read(agent, "antigravity-home")).toEqual([]);
	});

	it("keeps a projectless SSH Run's logins distinct from a matching local folder", async () => {
		const agent = agentFixture({
			...started, projectId: started.id,
			canonicalSpawn: { schemaVersion: 1, operationId: "spawn", backendProfileId: "server" },
			runtimeBinding: {
				...managedBindingFixture(), source: "ssh", hostId: "host-1", backendProfileId: "server",
				commandBridgeNonce: "bridge", createIdempotencyKey: "create", credentialId: "home",
			},
		});
		useStore.setState({
			projects: [], agents: [agent],
			accounts: [{ id: "home", name: "Home", provider: "antigravity", dir: "/local/work" }],
		});
		get.mockResolvedValue(registry([own("work")]));
		expect(await read(agent, "work")).toEqual(["work"]);
		expect(client).toHaveBeenCalledWith("server");
	});

	it("keeps a folderless Chat's SSH logins distinct despite a local folder alias", async () => {
		const chat = agentFixture({
			provider: "antigravity",
			projectId: "agent-1",
			conversationId: "conversation-1",
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "ssh-dev",
				interactionSessionId: "interaction-1",
			},
			executionProfile: {
				kind: "credential_reference",
				reference_id: "antigravity-work",
				credential_generation: "generation-one",
			},
		});
		useStore.setState({
			projects: [],
			accounts: [
				{
					id: "acc-work",
					provider: "antigravity",
					name: "Work",
					dir: "/home/me/.dure/accounts/antigravity-work",
				},
			],
		});
		get.mockResolvedValue(
			registry([own("acc-work", 0, "two"), own("antigravity-work", 2, "one")]),
		);
		expect(await read(chat, "acc-work")).toEqual([
			"antigravity-work",
			"acc-work",
		]);
		expect(client).toHaveBeenCalledExactlyOnceWith("ssh-dev");
	});

	it("asks the agent's own backend, and only for a provider that needs it", async () => {
		expect(await read()).toEqual(["home", "work"]);
		expect(client).toHaveBeenCalledWith("local");
		expect(get).toHaveBeenCalledWith("antigravity");

		get.mockClear();
		expect(await read({ ...started, provider: "claude" })).toEqual([]);
		expect(get).not.toHaveBeenCalled();
	});

	it("asks nothing of an agent without a conversation, unless the backend knew of one", async () => {
		const project = {
			id: "project-1",
			path: "/srv/app",
			kind: "ssh",
			sshHostId: "host-1",
		} as Project;
		useStore.setState({ projects: [project] });
		const fresh = agentFixture({
			...started,
			conversationId: undefined,
			runtimeBinding: {
				...managedBindingFixture(),
				source: "ssh",
				hostId: "host-1",
				commandBridgeNonce: "bridge-1",
				createIdempotencyKey: "create-1",
				backendProfileId: "server",
				credentialId: "home",
			},
		});
		expect(await read(fresh)).toEqual([]);
		expect(get).not.toHaveBeenCalled();
		expect(await read(fresh, "work", true)).toEqual(["home", "work"]);
		expect(client).toHaveBeenCalledWith("server");
	});

	it("says when the backend is too old to share, instead of switching", async () => {
		get.mockResolvedValue(registry(null));
		await expect(read()).rejects.toThrow(t("agents.accountSharing.unsupported"));
	});
});
