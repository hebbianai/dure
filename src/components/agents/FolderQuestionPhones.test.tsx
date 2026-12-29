// @vitest-environment jsdom
import { act, cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { FolderQuestionPhones } from "@/components/agents/FolderQuestionPhones";
import { t } from "@/lib/i18n";
import type { FolderQuestion } from "@/lib/ipc/dureFolderQuestions";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { useStore } from "@/store";

const mocks = vi.hoisted(() => ({
	listen: vi.fn(async (_event: string, _heard: (event: { payload: unknown }) => void) => () => {}),
	names: vi.fn(async (_names: unknown) => {}),
	note: vi.fn(),
	error: vi.fn(),
	list: vi.fn(async (_agentId: string, _options: { work: { profile: string } }) => {}),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));
vi.mock("@/lib/ipc/dureFolderQuestions", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureFolderQuestions")>()),
	nameFolderQuestions: mocks.names,
}));
vi.mock("@/lib/toast", () => ({ showToast: mocks.note, showErrorToast: mocks.error }));
vi.mock("@/lib/agents/unlistedAgentListing", () => ({ listUnlistedAgent: mocks.list }));

const agent = "review";
const folder = "/Users/dev/outside";
const phone = "Dev's phone";

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
	useStore.setState({ sshHosts: [], agents: [] });
	useBackendCompatibilityStore.setState({ profiles: [] });
});

describe("the names of what waits, for the person's phones", () => {
	const waits = (operationId: string, more: Partial<FolderQuestion> = {}): FolderQuestion => ({
		operationId,
		folder: "/srv/cedar",
		provider: "claude",
		account: null,
		agentName: agent,
		askedBy: null,
		askedAtMs: 1,
		accountGone: false,
		schedule: null,
		...more,
	});
	const named = (waiting: readonly FolderQuestion[]) => {
		render(<FolderQuestionPhones waiting={waiting} />);
		return mocks.names.mock.calls[0][0] as { operationId: string; askedBy?: string }[];
	};

	it("have the server's own, after this computer's", () => {
		const address = { host: "build.example", port: 22, user: "dev" };
		useStore.setState({ sshHosts: [{ ...address, id: "host-1", name: "Build box", auth: "auto" }] });
		useBackendCompatibilityStore.setState({
			profiles: [
				{
					id: "ssh-box",
					default: false,
					kind: "ssh",
					target: { source: "ssh", hostId: "ssh-box", appHostId: "host-1", remote: address },
					missingCapabilities: [],
					protocolSupported: true,
				},
			],
		});
		const provider = "Claude Code";
		const waiting = [
			waits("run-1", { account: "claude-work", server: "ssh-box" }),
			waits("run-1"),
			waits("run-2", { server: "gone-box" }),
		];
		expect(named(waiting)).toEqual([
			{ operationId: "run-1", provider },
			{ operationId: "run-1", provider, account: "claude-work", server: { id: "ssh-box", name: "Build box" } },
			{ operationId: "run-2", provider, server: { id: "gone-box", name: "gone-box" } },
		]);
	});

	it("take a server's word for no agent elsewhere, and one server's many hide none of another's", () => {
		const listed = (id: string, name: string, binding: object) => ({
			id,
			name,
			runtimeBinding: { runtime: "hmux_managed_v1", ...binding },
		});
		useStore.setState({
			agents: [
				listed("agent-1", "planner", { source: "local" }),
				listed("agent-2", "lead", { source: "ssh", backendProfileId: "z-box" }),
			] as never,
		});
		const many = Array.from({ length: 70 }, (_, n) =>
			waits(`many-${n}`, { server: "a-box", askedBy: { agentId: "agent-1" } }),
		);
		const names = named([...many, waits("one", { server: "z-box", askedBy: { agentId: "agent-2" } })]);
		expect(names).toHaveLength(64);
		expect(names.slice(0, 3).map(({ operationId, askedBy }) => [operationId, askedBy])).toEqual([
			["many-0", "agent-1"],
			["one", "lead"],
			["many-1", "agent-1"],
		]);
	});
});

describe("a Trust pressed on the person's phone", () => {
	const trusted = async (receipt: unknown, server?: string, moves?: boolean) => {
		render(<FolderQuestionPhones waiting={[]} />);
		const [event, heard] = mocks.listen.mock.calls[0];
		expect(event).toBe("folder-trust://from-phone");
		const payload = { agentName: agent, folder, provider: "claude", phone, receipts: [receipt], server: server ?? null, moves };
		await act(async () => heard({ payload }));
	};

	it("says on the computer which agent started, for which folder and from which phone", async () => {
		await trusted({ state: "succeeded", plan: { agentId: "agent-1" } });
		const said = t("agents.folderTrust.startedFromPhone", { agent, folder, phone });
		expect(mocks.note.mock.calls).toEqual([[said, { ms: 6_000, path: folder }]]);
		for (const name of [agent, folder, phone]) expect(said).toContain(name);
		expect(mocks.error).not.toHaveBeenCalled();
	});

	it("says that an agent moved", async () => {
		const provider = "Claude Code";
		await trusted({ status: "completed" }, undefined, true);
		expect(mocks.note.mock.calls[0][0]).toBe(t("agents.folderTrust.movedFromPhone", { agent, provider, folder, phone }));
		expect(mocks.list).not.toHaveBeenCalled();
	});

	it("lists the agent that started on the server it is on", async () => {
		await trusted({ state: "succeeded", plan: { agentId: "agent-1" } }, "ssh-box");
		expect(mocks.list.mock.calls.map(([id, { work }]) => [id, work.profile])).toEqual([
			["agent-1", "ssh-box"],
		]);
	});

	it("says instead that the agent couldn't start", async () => {
		await trusted(null);
		expect(mocks.note).not.toHaveBeenCalled();
		expect(mocks.error).toHaveBeenCalledWith(t("agents.folderTrust.startFailed", { agent }));
	});

	it("reports it when the window can't hear of them", async () => {
		const reported = vi.spyOn(console, "error").mockImplementation(() => {});
		mocks.listen.mockRejectedValueOnce(new Error("no bridge"));
		const view = render(<FolderQuestionPhones waiting={[]} />);
		await act(async () => {});
		expect(reported).toHaveBeenCalledOnce();
		view.unmount();
		reported.mockRestore();
	});
});
