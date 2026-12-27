// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ChatCloudChanges, ChatCloudQuestionContext } from "@/components/agents/chat/ChatCloudBranch";
import { useCloudQuestion } from "@/components/agents/chat/useCloudQuestion";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { openCloudQuestion } from "@/lib/agents/chat/cloudQuestion";
import { t } from "@/lib/i18n";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";

const seen = vi.hoisted(() => ({ main: true, allow: vi.fn(async (_repository: string) => {}), toast: vi.fn() }));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	backendSupports: vi.fn(async () => true),
}));
vi.mock("@/lib/ipc/dureCloudPush", () => ({ allowCloudPush: seen.allow }));
vi.mock("@/lib/workspace/window/windows", async (original) => ({
	...(await original<typeof import("@/lib/workspace/window/windows")>()),
	isMainWindow: () => seen.main,
}));
vi.mock("@/lib/toast", async (original) => ({
	...(await original<typeof import("@/lib/toast")>()),
	showErrorToast: seen.toast,
}));

const branch = "codex/dure-1";
const answer = vi.fn(async (_message?: string) => {});

function session(name: string | undefined, backendProfileId = "local"): AgentChatSessionView {
	const fixture = chatComposerSessionFixture("codex");
	return {
		...fixture,
		draftIdentity: { ...fixture.draftIdentity, backendProfileId },
		answerCloudQuestion: answer,
		page: {
			...fixture.page!,
			rows: [
				{
					cursor: { epoch: "timeline-1", sequence: 1 },
					item: {
						itemId: "waiting",
						turnId: null,
						clientMessageId: null,
						providerMessageId: null,
						createdAtMs: 1,
						body: {
							type: "provider_evidence",
							namespace: "dure",
							kind: "cloud_changes_waiting",
							value: { branch, repository: "public", ...(name ? { name } : {}) },
						},
					},
				},
			],
		},
	};
}

function Row({ of }: { of: AgentChatSessionView }) {
	const question = useCloudQuestion(of, false);
	const waiting = openCloudQuestion(of)!.waiting;
	return (
		<ChatCloudQuestionContext.Provider value={question}>
			<ChatCloudChanges waiting={waiting} itemId="waiting" rowKey="new" />
			<ChatCloudChanges waiting={waiting} itemId="older" rowKey="old" />
		</ChatCloudQuestionContext.Provider>
	);
}

async function show(of: AgentChatSessionView) {
	render(<Row of={of} />);
	await act(async () => undefined);
	return screen.getAllByRole("button").map((button) => button.textContent);
}
const press = (copy: "bring" | "always" | "notNow") =>
	act(async () => void fireEvent.click(screen.getByRole("button", { name: t(`agents.chat.cloudQuestion.${copy}`) })));

beforeEach(() => {
	vi.clearAllMocks();
	seen.main = true;
});
afterEach(cleanup);

describe("the question whether to bring a cloud agent's changes here", () => {
	it("asks on the newest turn alone, and sends the agent the request", async () => {
		expect(await show(session("sample/repo"))).toEqual([
			t("agents.chat.cloudQuestion.bring"),
			t("agents.chat.cloudQuestion.always"),
			t("agents.chat.cloudQuestion.notNow"),
		]);
		expect(screen.getByText(t("agents.chat.cloudQuestion.stays"))).toBeTruthy();
		await press("bring");
		expect(answer).toHaveBeenCalledWith(t("agents.chat.cloudQuestion.message", { branch }));
		expect(seen.allow).not.toHaveBeenCalled();
		await press("notNow");
		expect(answer).toHaveBeenLastCalledWith(undefined);
	});

	it("keeps Always before it sends, and sends nothing when it can't", async () => {
		await show(session("sample/repo"));
		seen.allow.mockRejectedValueOnce(new Error("Disk full"));
		await press("always");
		expect(seen.toast).toHaveBeenCalledWith(expect.stringContaining("Disk full"));
		expect(answer).not.toHaveBeenCalled();
		await press("always");
		expect(seen.allow).toHaveBeenLastCalledWith("sample/repo");
		expect(answer).toHaveBeenCalledWith(t("agents.chat.cloudQuestion.messageAlways", { branch }));
	});

	it("offers Always only where the main window can keep it", async () => {
		const once = [t("agents.chat.cloudQuestion.bring"), t("agents.chat.cloudQuestion.notNow")];
		expect(await show(session("sample/repo", "server-1"))).toEqual(once);
		cleanup();
		expect(await show(session(undefined))).toEqual(once);
		cleanup();
		seen.main = false;
		expect(await show(session("sample/repo"))).toEqual(once);
	});
});
