import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { buildQuickDispatchPrompt } from "@/lib/agents/quickDispatch/quickDispatchPrompt";
import * as transfer from "@/lib/files/sessionFileTransfer";
import { t } from "@/lib/i18n";
import * as input from "@/lib/sessions/managed/managedAgentInput";
import { ManagedAgentInputError } from "@/lib/sessions/managed/managedAgentInputError";
import { draftAt, useComposerDrafts } from "@/lib/team/composerDrafts";
import { noticeText } from "@/lib/team/teamNotices";
import { sendWriteFirstDraft, writeFirstPlace } from "@/lib/work/sendWriteFirst";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import type { Agent } from "@/types";

const remote = (backendProfileId?: string) => managedAgentFixture({
	sessionKind: "ssh",
	runtimeBinding: {
		schemaVersion: 1, runtime: "hmux_managed_v1", source: "ssh", hostId: "host-1",
		sessionId: "session-1", workspaceId: "workspace", createIdempotencyKey: "create",
		commandBridgeNonce: "nonce", backendProfileId,
	},
});
const agent = remote();
const place = writeFirstPlace("local", agent.id);
const { change } = useComposerDrafts.getState();
const draft = () => draftAt(useComposerDrafts.getState(), place);
const file = { fileName: "shot.png", mediaType: "image/png", bytes: 3, dataB64: "AQID" };
const list = {
	openWith: vi.fn(async () => ({ refused: { reason: "unavailable" } })),
	workspaceOf: vi.fn(),
};
const send = (profile = "local") =>
	sendWriteFirstDraft(writeFirstPlace(profile, agent.id), { profile, agentId: agent.id }, list);

function showAgents(...agents: Agent[]) {
	vi.spyOn(useStore, "getState").mockReturnValue({ ...useStore.getState(), agents });
}

beforeEach(() => {
	showAgents(agent);
	useAgentAttention.setState({ displayStates: { [agent.id]: "waiting" } });
	vi.spyOn(input, "sendHmuxAgentCommandInput").mockResolvedValue({ terminalEpoch: "epoch" });
	list.openWith.mockClear();
});

afterEach(() => {
	vi.restoreAllMocks();
	useAgentAttention.setState(useAgentAttention.getInitialState());
	useComposerDrafts.setState(useComposerDrafts.getInitialState());
});

describe("Work's first message to a terminal agent", () => {
	it.each([
		["this computer", managedAgentFixture(), "local", "waiting"],
		["a server's backend", remote("server"), "server", "waiting"],
		["a server's unreachable backend", remote("server"), "server", "unknown"],
		["an ended agent of an unreachable backend", remote("server"), "server", "exited"],
	] as const)("keeps the existing conversation path for %s", async (_, app, profile, state) => {
		showAgents(app);
		useAgentAttention.setState({ displayStates: { [app.id]: state } });
		change(writeFirstPlace(profile, app.id), () => ({ body: "Hello" }));
		await send(profile);
		expect(list.openWith).toHaveBeenCalledExactlyOnceWith(profile, app.id);
		expect(input.sendHmuxAgentCommandInput).not.toHaveBeenCalled();
	});

	it("keeps the backend profile in the address when two agents share an ID", async () => {
		showAgents(agent, remote("server"));
		const server = writeFirstPlace("server", agent.id);
		change(server, () => ({ body: "For the backend" }));
		change(place, () => ({ body: "For the terminal" }));
		await send("server");
		await send();
		expect(list.openWith).toHaveBeenCalledExactlyOnceWith("server", agent.id);
		expect(input.sendHmuxAgentCommandInput).toHaveBeenCalledExactlyOnceWith(agent, "For the terminal", true, 0);
	});

	it.each(["working", "unknown", "error", "limit", "signedOut"] as const)("sends and arms completion when the agent state is %s", async (state) => {
		useAgentAttention.setState({ displayStates: { [agent.id]: state } });
		change(place, () => ({ body: "Hello" }));
		expect(await send()).toEqual({ taken: true, kept: false });
		expect(useAgentAttention.getState().armedCompletions).toEqual({ [agent.sessionId]: true });
		expect(input.sendHmuxAgentCommandInput).toHaveBeenCalledExactlyOnceWith(agent, "Hello", true, 0);
	});

	it.each([
		["limit", "work.conversation.terminalMenu"],
		["signedOut", "work.conversation.terminalMenu"],
		["error", "agents.nativeChat.error.terminalDraft"],
		["waiting", "agents.nativeChat.error.terminalDraft"],
	] as const)("says what holds the terminal's keys when the Host refuses the write in state %s", async (state, reason) => {
		const error = new ManagedAgentInputError("hmux_input_draft_pending", "held");
		error.deliveryState = "not_written";
		vi.mocked(input.sendHmuxAgentCommandInput).mockRejectedValue(error);
		useAgentAttention.setState({ displayStates: { [agent.id]: state } });
		change(place, () => ({ body: "Hello" }));
		expect(await send()).toEqual({ taken: false, kept: false });
		expect(draft()).toMatchObject({ body: "Hello", sending: false });
		expect(noticeText(draft().notice!, undefined)).toBe(t(reason));
		expect(useAgentAttention.getState().armedCompletions).toEqual({});
	});

	it("writes nothing when the ended session has no recorded conversation", async () => {
		useAgentAttention.setState({ displayStates: { [agent.id]: "exited" } });
		change(place, () => ({ body: "Hello" }));
		expect(await send()).toEqual({ taken: false, kept: false });
		expect(input.sendHmuxAgentCommandInput).not.toHaveBeenCalled();
		expect(list.openWith).not.toHaveBeenCalled();
		expect(draft()).toMatchObject({ body: "Hello", sending: false });
		expect(noticeText(draft().notice!, undefined)).toBe(t("agents.update.state.conversationUnknown"));
	});

	it.each(["before", "during"] as const)("keeps the whole draft if a question appears %s upload", async (when) => {
		const ask = () => useAgentAttention.setState({ displayStates: { [agent.id]: "input" } });
		if (when === "before") ask();
		const save = vi.spyOn(transfer, "saveSessionFiles").mockImplementation(async () => {
			ask();
			return ["/tmp/server/shot.png"];
		});
		change(place, () => ({ body: "Review", files: [file] }));
		const result = await send();
		expect(save).toHaveBeenCalledTimes(when === "before" ? 0 : 1);
		expect(input.sendHmuxAgentCommandInput).not.toHaveBeenCalled();
		expect(result).toEqual({ taken: false, kept: false });
		expect(draft()).toMatchObject({ body: "Review", files: [file], sending: false });
		expect(noticeText(draft().notice!, undefined)).toBe(t("agents.nativeChat.error.attentionPending"));
		expect(useAgentAttention.getState().armedCompletions).toEqual({});
	});

	it("refuses an oversized body before uploading any files", async () => {
		const save = vi.spyOn(transfer, "saveSessionFiles").mockResolvedValue(["/tmp/server/shot.png"]);
		const body = `${"한".repeat(input.MAX_MANAGED_AGENT_INPUT_BYTES / 3)}a`;
		change(place, () => ({ body, files: [file] }));
		expect(await send()).toEqual({ taken: false, kept: false });
		expect(save).not.toHaveBeenCalled();
		expect(input.sendHmuxAgentCommandInput).not.toHaveBeenCalled();
		expect(draft()).toMatchObject({ body, files: [file], sending: false });
		expect(noticeText(draft().notice!, undefined)).toBe(t("work.conversation.terminalTooLong"));
	});

	it("counts the server path and Enter and accepts a write exactly at the limit", async () => {
		const paths = ["/tmp/사진/shot.png"];
		vi.spyOn(transfer, "saveSessionFiles").mockResolvedValue(paths);
		const suffix = buildQuickDispatchPrompt("x", paths).slice(1);
		const body = "a".repeat(input.MAX_MANAGED_AGENT_INPUT_BYTES - new TextEncoder().encode(suffix).byteLength);
		change(place, () => ({ body, files: [file] }));
		expect(await send()).toEqual({ taken: false, kept: false });
		expect(input.sendHmuxAgentCommandInput).not.toHaveBeenCalled();
		expect(draft()).toMatchObject({ body, files: [file], sending: false });
		expect(noticeText(draft().notice!, undefined)).toBe(t("work.conversation.terminalTooLong"));

		const shorter = body.slice(1);
		change(place, () => ({ body: shorter }));
		expect(await send()).toEqual({ taken: true, kept: false });
		expect(input.sendHmuxAgentCommandInput).toHaveBeenCalledExactlyOnceWith(agent, shorter + suffix, true, 0);
		expect(draft()).toMatchObject({ body: "", files: [], sending: false });
	});

	it("locks the same draft for Work and the quick message window through a file-only upload", async () => {
		let finish!: (paths: string[]) => void;
		const save = vi.spyOn(transfer, "saveSessionFiles").mockImplementation(
			() => new Promise((resolve) => { finish = resolve; }),
		);
		change(place, () => ({ files: [file] }));
		const first = send();
		expect(await send()).toBeUndefined();
		expect(save).toHaveBeenCalledExactlyOnceWith("host-1", [{ fileName: "shot.png", dataB64: "AQID" }]);
		expect(draft()).toMatchObject({ sending: true, files: [file] });
		expect(input.sendHmuxAgentCommandInput).not.toHaveBeenCalled();
		const later = { ...file, fileName: "later.png" };
		change(place, () => ({ files: [file, later] }));
		finish(["/tmp/server/shot.png"]);
		expect(await first).toEqual({ taken: true, kept: false });
		expect(input.sendHmuxAgentCommandInput).toHaveBeenCalledExactlyOnceWith(
			agent, buildQuickDispatchPrompt("", ["/tmp/server/shot.png"]), true, 0,
		);
		expect(list.openWith).not.toHaveBeenCalled();
		expect(draft()).toMatchObject({ sending: false, files: [later] });
	});

	it("keeps the whole draft if a file cannot reach the server", async () => {
		vi.spyOn(transfer, "saveSessionFiles").mockRejectedValue(new Error("Upload failed"));
		change(place, () => ({ body: "Review", files: [file] }));
		expect(await send()).toEqual({ taken: false, kept: false });
		expect(input.sendHmuxAgentCommandInput).not.toHaveBeenCalled();
		expect(list.openWith).not.toHaveBeenCalled();
		expect(draft()).toMatchObject({ body: "Review", files: [file], sending: false });
		expect(noticeText(draft().notice!, undefined)).toBe(t("team.notice.uploadLost"));
	});

	it("sends no partial message if a file has no bytes", async () => {
		const save = vi.spyOn(transfer, "saveSessionFiles");
		const files = [file, { ...file, fileName: "missing.png", dataB64: undefined }];
		change(place, () => ({ body: "Compare", files }));
		await send();
		expect(save).not.toHaveBeenCalled();
		expect(input.sendHmuxAgentCommandInput).not.toHaveBeenCalled();
		expect(draft()).toMatchObject({ body: "Compare", files, sending: false, notice: { reason: "unknown_attachment" } });
	});

	it.each([
		["ended", "work.conversation.terminalEnded"],
		["replaced", "agents.nativeChat.error.changed"],
	] as const)("does not write if the agent's session %s during upload", async (changeDuringUpload, reason) => {
		vi.spyOn(transfer, "saveSessionFiles").mockImplementation(async () => {
			if (changeDuringUpload === "ended") {
				useAgentAttention.setState({ displayStates: { [agent.id]: "exited" } });
			} else {
				showAgents(remote("server"));
			}
			return ["/tmp/server/shot.png"];
		});
		change(place, () => ({ body: "Review", files: [file] }));
		await send();
		expect(input.sendHmuxAgentCommandInput).not.toHaveBeenCalled();
		expect(list.openWith).not.toHaveBeenCalled();
		expect(draft()).toMatchObject({ body: "Review", files: [file], sending: false });
		expect(noticeText(draft().notice!, undefined)).toBe(t(reason));
	});

	it.each(["unknown", "not_written"] as const)(
		"does not replay an exit reported after command dispatch (%s)", async (deliveryState) => {
			const error = new ManagedAgentInputError("hmux_session_exited", "exited during input");
			error.deliveryState = deliveryState;
			vi.mocked(input.sendHmuxAgentCommandInput).mockRejectedValue(error);
			const first = vi.spyOn(input, "sendHmuxInitialAgentPrompt");
			change(place, () => ({ body: "Wait" }));
			expect(await send()).toEqual({ taken: false, kept: false });
			expect(input.sendHmuxAgentCommandInput).toHaveBeenCalledExactlyOnceWith(agent, "Wait", true, 0);
			expect(first).not.toHaveBeenCalled();
			expect(draft()).toMatchObject({
				body: "Wait", sending: false,
				notice: { reason: deliveryState === "unknown" ? "terminal.unconfirmed" : "terminal.refused" },
			});
		},
	);

	it.each(["unknown", "body_written_submit_unknown"] as const)(
		"keeps the words and warns without retrying when delivery is %s", async (state) => {
			const error = new ManagedAgentInputError("interrupted", "lost reply");
			error.deliveryState = state;
			vi.mocked(input.sendHmuxAgentCommandInput).mockRejectedValue(error);
			change(place, () => ({ body: "Hello" }));
			expect(await send()).toEqual({ taken: false, kept: false });
			expect(draft()).toMatchObject({ body: "Hello", sending: false });
			expect(noticeText(draft().notice!, undefined)).toBe(t("work.conversation.terminalUnconfirmed"));
			expect(input.sendHmuxAgentCommandInput).toHaveBeenCalledExactlyOnceWith(agent, "Hello", true, 0);
			expect(useAgentAttention.getState().armedCompletions).toEqual({});
			expect(list.openWith).not.toHaveBeenCalled();
		},
	);
});
