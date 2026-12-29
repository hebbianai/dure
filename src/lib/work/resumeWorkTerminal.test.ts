// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { installAgentAttentionWatch } from "@/lib/agents/agentAttentionWatch";
import { buildQuickDispatchPrompt } from "@/lib/agents/quickDispatch/quickDispatchPrompt";
import { t } from "@/lib/i18n";
import { normalizePersistedAgents } from "@/lib/persistence/persistedAgents";
import { applyProjectedConversationIdentity } from "@/lib/sessions/managed/managedConversationIdentity";
import { draftAt, useComposerDrafts } from "@/lib/team/composerDrafts";
import { noticeText } from "@/lib/team/teamNotices";
import { sendWriteFirstDraft, writeFirstPlace } from "@/lib/work/sendWriteFirst";
import { useStore } from "@/store";
import { managedAgentFixture, stopFenceFixture } from "@/test/agentFixtures";

const ssh = vi.hoisted(() => ({
	catalog: vi.fn(), create: vi.fn(), input: vi.fn(), upload: vi.fn(), preflight: vi.fn(),
}));
vi.mock("@/lib/agents/remoteAccountOverlay", () => ({ preflightRemoteAccountLaunch: ssh.preflight }));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	remoteHmuxKnownHostTrust: async () => ({
		schemaVersion: 1, hostId: "build", hostKeyFingerprints: ["SHA256:abcdefghijklmnop"],
	}),
	prepareTrustedSshTarget: async () => ({ hostId: "build", host: "build.test" }),
	uploadSshFilesToTempDirectory: ssh.upload,
	remoteHmuxCatalog: ssh.catalog,
	remoteHmuxManagedCreateAdvance: ssh.create,
	remoteHmuxCommandInput: ssh.input,
}));

const host = { id: "build", name: "Build", host: "build.test", port: 22, user: "dev", auth: "auto" } as const;
const project = { id: "repo", name: "Repo", path: "/repo", isRepo: true, kind: "ssh", sshHostId: host.id } as const;
const binding = {
	schemaVersion: 1, runtime: "hmux_managed_v1", source: "ssh", hostId: host.id,
	sessionId: "old", workspaceId: project.id, createIdempotencyKey: "old", commandBridgeNonce: "bridge_old",
	stopFence: stopFenceFixture(), initialPromptDigest: `sha256:${"a".repeat(64)}`,
} as const;
const agent = managedAgentFixture({ sessionKind: "ssh", sessionId: "old", projectId: project.id, runtimeBinding: binding });
const conversationId = "provider-thread";
const [ended] = normalizePersistedAgents(applyProjectedConversationIdentity([agent], {
	...binding.stopFence, sessionId: agent.sessionId, workspaceId: project.id, providerId: agent.provider,
	source: "provider_event", conversationId, revision: "2", observedThroughOutputSeq: "3",
}));
const session = {
	...binding.stopFence, sessionClass: "managed", providerId: agent.provider, workspaceId: project.id,
	capabilities: [], supportedProtocol: { minimum: { major: 1, minor: 0 }, maximum: { major: 1, minor: 0 } },
};
const catalog = (sessionId: string, lifecycle: "ready" | "exited", terminalEpoch = binding.stopFence.terminalEpoch) => ({
	schemaVersion: 1, hostId: host.id, sessions: [{ ...session, sessionId, lifecycle, terminalEpoch }],
});
const file = { fileName: "log.txt", mediaType: "text/plain", bytes: 1, dataB64: "YQ==" };
const note = { body: "Continue", files: [file] };
const place = writeFirstPlace("local", agent.id);
const draft = () => draftAt(useComposerDrafts.getState(), place);
const list = { openWith: vi.fn(), workspaceOf: vi.fn() };
const send = () => sendWriteFirstDraft(place, { profile: "local", agentId: agent.id }, list);
let stop: () => void;

beforeEach(() => {
	vi.resetAllMocks();
	useStore.setState({
		agents: [ended], projects: [project], sshHosts: [host], agentActivity: { [agent.id]: "exited" },
		sessionCwd: { old: agent.worktreePath }, sessionAgentRuntimeState: {},
	});
	stop = installAgentAttentionWatch();
	useComposerDrafts.getState().change(place, () => note);
	ssh.catalog.mockResolvedValue(catalog("old", "exited"));
	ssh.create.mockImplementation(async ({ sessionId, idempotencyKey }) => {
		const ready = catalog(sessionId, "ready", "new-epoch");
		ssh.catalog.mockResolvedValue(ready);
		return { state: "current", receipt: { session: ready.sessions[0], idempotencyKey } };
	});
	ssh.upload.mockResolvedValue(["/saved/log.txt"]);
	ssh.input.mockResolvedValue({ terminalEpoch: "new-epoch" });
});

afterEach(() => {
	stop();
	useComposerDrafts.setState(useComposerDrafts.getInitialState());
	useAgentAttention.setState(useAgentAttention.getInitialState());
	expect(list.openWith).not.toHaveBeenCalled();
});

it("resumes the persisted provider conversation in its checkout before sending one guarded message", async () => {
	const first = send();
	expect(await send()).toBeUndefined();
	expect(draft()).toMatchObject({ ...note, sending: true });
	expect(await first).toEqual({ taken: true, kept: false });
	const { agents: [next], sessionCwd } = useStore.getState();
	expect(next.id).toBe(agent.id);
	expect(next.sessionId).not.toBe(agent.sessionId);
	expect(sessionCwd).toEqual({ [next.sessionId]: agent.worktreePath });
	expect(ssh.create).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
		sessionId: next.sessionId, workspaceId: project.id, providerId: agent.provider, conversationId,
		cwd: agent.worktreePath, target: expect.objectContaining({ hostId: host.id }),
	}));
	expect(ssh.create.mock.calls[0][0]).not.toHaveProperty("initialPrompt");
	expect(ssh.upload).toHaveBeenCalledExactlyOnceWith({ host: host.host }, [{ fileName: file.fileName, dataB64: file.dataB64 }]);
	expect(ssh.upload).toHaveBeenCalledBefore(ssh.input);
	expect(ssh.create).toHaveBeenCalledBefore(ssh.input);
	expect(ssh.input).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
		target: expect.objectContaining({ hostId: host.id }),
		session: expect.objectContaining({ sessionId: next.sessionId, terminalEpoch: "new-epoch" }),
		text: buildQuickDispatchPrompt(note.body, ["/saved/log.txt"]), submit: true, draftGuardWaitMs: 0,
	}));
	expect(useAgentAttention.getState().armedCompletions).toEqual({ [next.sessionId]: true });
	expect(useAgentAttention.getState().displayStates[agent.id]).not.toBe("exited");
	expect(draft()).toMatchObject({ body: "", files: [], sending: false });
});

it.each([
	["conversation", "agents.update.state.conversationUnknown"],
	["folder", "agents.chat.restoreFolder"],
	["host", "common.hostNotFound"],
	["unreachable", "workspace.healthReason.serverUnreached"],
	["SSH route lost", "workspace.healthReason.serverUnreached"],
	["still running", "terminal.recovery.sessionEndUnconfirmed"],
] as const)("keeps the draft without starting a new conversation for a missing or unsafe target (%s)", async (why, key) => {
	if (why === "conversation") useStore.setState({ agents: [agent] });
	if (why === "folder") useStore.setState({ agents: [{ ...ended, worktreePath: " " }] });
	if (why === "host") useStore.setState({ sshHosts: [] });
	if (why === "unreachable") ssh.catalog.mockRejectedValue(new Error("ssh: timed out"));
	if (why === "SSH route lost") ssh.catalog.mockRejectedValue({
		code: "hmux_ssh_unreachable", message: "No route to host", retryDirective: "reconnect",
	});
	if (why === "still running") ssh.catalog.mockResolvedValue(catalog("old", "ready"));
	expect(await send()).toEqual({ taken: false, kept: false });
	expect(ssh.create).not.toHaveBeenCalled();
	expect(ssh.input).not.toHaveBeenCalled();
	expect(draft()).toMatchObject({ ...note, sending: false });
	expect(noticeText(draft().notice!, undefined)).toBe(t(key));
});

it("retries an unanswered resume with the same create key and conversation, then sends once", async () => {
	ssh.create.mockRejectedValueOnce(new Error("lost reply"));
	expect(await send()).toEqual({ taken: false, kept: false });
	expect(ssh.input).not.toHaveBeenCalled();
	expect(draft()).toMatchObject({ ...note, sending: false });
	expect(await send()).toEqual({ taken: true, kept: false });
	expect(ssh.create).toHaveBeenCalledTimes(2);
	expect(ssh.create.mock.calls[1][0]).toEqual(ssh.create.mock.calls[0][0]);
	expect(ssh.create.mock.calls[1][0].conversationId).toBe(conversationId);
	expect(ssh.input).toHaveBeenCalledOnce();
});

it("keeps the files and words together if upload fails", async () => {
	ssh.upload.mockRejectedValue(new Error("offline"));
	expect(await send()).toEqual({ taken: false, kept: false });
	expect(draft()).toMatchObject({ ...note, sending: false, notice: { reason: "hosting.upload_lost" } });
	expect(ssh.input).not.toHaveBeenCalled();
});

it("does not launch at the repository root when the server lost the saved checkout", async () => {
	ssh.preflight.mockRejectedValueOnce(Object.assign(new Error("cd failed"), { reason: "cwd_unavailable" }));
	expect(await send()).toEqual({ taken: false, kept: false });
	expect(ssh.create).not.toHaveBeenCalled();
	expect(ssh.input).not.toHaveBeenCalled();
	expect(draft()).toMatchObject({ ...note, sending: false });
	expect(noticeText(draft().notice!, undefined)).toBe(t("agents.chat.restoreFolder"));
});

it("keeps the text written while the previous draft was on its way", async () => {
	ssh.input.mockImplementationOnce(async () => {
		useComposerDrafts.getState().change(place, () => ({ body: "Later" }));
		return { terminalEpoch: "new-epoch" };
	});
	expect(await send()).toEqual({ taken: true, kept: false });
	expect(ssh.input).toHaveBeenCalledOnce();
	expect(draft()).toMatchObject({ body: "Later", files: [], sending: false });
});

it("never sends a message to a replacement with the same conversation and folder", async () => {
	ssh.catalog.mockImplementationOnce(async () => {
		const sessionId = "replacement";
		useStore.setState({ agentActivity: { [agent.id]: "waiting" }, agents: [{
			...ended, sessionId, runtimeBinding: { ...binding, sessionId, createIdempotencyKey: sessionId },
		}] });
		ssh.catalog.mockResolvedValue(catalog(sessionId, "ready"));
		return catalog("old", "exited");
	});
	expect(await send()).toEqual({ taken: false, kept: false });
	expect(ssh.input).not.toHaveBeenCalled();
	expect(ssh.create).not.toHaveBeenCalled();
	expect(draft()).toMatchObject({ ...note, sending: false });
});

it("refuses a different host under the same registration during upload", async () => {
	ssh.upload.mockImplementationOnce(async () => {
		useStore.setState({ sshHosts: [{ ...host, host: "another.test" }] });
		return ["/saved/log.txt"];
	});
	expect(await send()).toEqual({ taken: false, kept: false });
	expect(ssh.input).not.toHaveBeenCalled();
	expect(draft()).toMatchObject({ ...note, sending: false, notice: { reason: "terminal.changed" } });
});

it("does not send to another provider conversation opened while resolving the SSH route", async () => {
	ssh.upload.mockImplementationOnce(async () => {
		ssh.catalog.mockImplementationOnce(async () => {
			const [next] = useStore.getState().agents;
			useStore.setState({ agents: [{ ...next, conversationId: "different" }] });
			return catalog(next.sessionId, "ready", "new-epoch");
		});
		return ["/saved/log.txt"];
	});
	expect(await send()).toEqual({ taken: false, kept: false });
	expect(ssh.create).toHaveBeenCalledOnce();
	expect(ssh.input).not.toHaveBeenCalled();
	expect(draft()).toMatchObject({ ...note, sending: false, notice: { reason: "terminal.changed" } });
});

it("refuses a question on the resumed terminal instead of submitting Enter", async () => {
	ssh.upload.mockImplementationOnce(async () => {
		useAgentAttention.setState({ displayStates: { [agent.id]: "input" } });
		return ["/saved/log.txt"];
	});
	expect(await send()).toEqual({ taken: false, kept: false });
	expect(ssh.input).not.toHaveBeenCalled();
	expect(draft()).toMatchObject({ ...note, sending: false, notice: { reason: "terminal.attention_pending" } });
});

it("does not resume in a folder substituted immediately after Send", async () => {
	const sending = send();
	useStore.setState({ agents: [{ ...ended, worktreePath: "/another" }] });
	expect(await sending).toEqual({ taken: false, kept: false });
	expect(ssh.create).not.toHaveBeenCalled();
	expect(ssh.input).not.toHaveBeenCalled();
	expect(draft()).toMatchObject({ ...note, sending: false });
});

it("does not send to a session substituted during exit confirmation", async () => {
	ssh.catalog.mockImplementationOnce(async () => {
		useStore.setState({ agents: [{ ...ended, worktreePath: "/another" }] });
		return catalog("old", "exited");
	});
	expect(await send()).toEqual({ taken: false, kept: false });
	expect(ssh.catalog).toHaveBeenCalledOnce();
	expect(ssh.create).not.toHaveBeenCalled();
	expect(ssh.input).not.toHaveBeenCalled();
	expect(draft()).toMatchObject({ ...note, sending: false });
});

it("never retries unconfirmed input after a successful resume", async () => {
	ssh.input.mockRejectedValue(new Error("lost reply"));
	expect(await send()).toEqual({ taken: false, kept: false });
	expect(ssh.input).toHaveBeenCalledOnce();
	expect(ssh.create).toHaveBeenCalledOnce();
	expect(draft()).toMatchObject({ ...note, sending: false, notice: { reason: "terminal.unconfirmed" } });
	expect(useAgentAttention.getState().armedCompletions).toEqual({});
});
