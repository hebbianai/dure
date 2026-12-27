// @vitest-environment jsdom
import { act, cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { FolderQuestionPhones } from "@/components/agents/FolderQuestionPhones";
import { t } from "@/lib/i18n";

const mocks = vi.hoisted(() => ({
	listen: vi.fn(async (_event: string, _heard: (event: { payload: unknown }) => void) => () => {}),
	note: vi.fn(),
	error: vi.fn(),
	list: vi.fn(async (_agentId: string, _options: { work: { profile: string } }) => {}),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));
vi.mock("@/lib/toast", () => ({ showToast: mocks.note, showErrorToast: mocks.error }));
vi.mock("@/lib/agents/unlistedAgentListing", () => ({ listUnlistedAgent: mocks.list }));

const agent = "review";
const folder = "/Users/dev/outside";
const phone = "Dev's phone";

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
});

describe("a Trust pressed on the person's phone", () => {
	const trusted = async (receipt: unknown, server?: string) => {
		render(<FolderQuestionPhones waiting={[]} />);
		const [event, heard] = mocks.listen.mock.calls[0];
		expect(event).toBe("folder-trust://from-phone");
		const payload = { agentName: agent, folder, provider: "claude", phone, receipts: [receipt], server: server ?? null };
		await act(async () => heard({ payload }));
	};

	it("says on the computer which agent started, for which folder and from which phone", async () => {
		await trusted({ state: "succeeded", plan: { agentId: "agent-1" } });
		const said = t("agents.folderTrust.startedFromPhone", { agent, folder, phone });
		expect(mocks.note.mock.calls).toEqual([[said, { ms: 6_000, path: folder }]]);
		for (const name of [agent, folder, phone]) expect(said).toContain(name);
		expect(mocks.error).not.toHaveBeenCalled();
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
