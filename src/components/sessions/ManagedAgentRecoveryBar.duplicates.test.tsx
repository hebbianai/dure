// @vitest-environment jsdom

import { chooseSelectValue } from "@/test/select";
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { requestManagedRecovery } from "@/lib/workspace/pane/paneMenuSignals";
import { useStore } from "@/store";
import { managedRehostAgentFixture } from "@/test/managedRehostFixtures";

const mocks = vi.hoisted(() => ({
	list: vi.fn(),
	resume: vi.fn(),
	fresh: vi.fn(),
}));
vi.mock("@/lib/ipc", async (original) => ({
	...(await original<typeof import("@/lib/ipc")>()),
	listConversations: mocks.list,
}));
vi.mock("@/lib/sessions/managed/managedConversationLaunch", () => ({
	ManagedConversationAlreadyActiveError: class extends Error {
		constructor(readonly agentId: string) {
			super();
		}
	},
	recoverExitedManagedConversationPane: mocks.resume,
}));
vi.mock("@/lib/sessions/managed/managedAgentFreshStart", () => ({
	startFreshManagedAgentPane: mocks.fresh,
}));

import { AgentExitedSessionSurface } from "@/components/agents/AgentExitedSessionSurface";
import { useManagedRecoveryRequest } from "@/components/agents/useManagedRecoveryRequest";

const source = managedRehostAgentFixture(0);
const peer = {
	...managedRehostAgentFixture(1),
	id: "agent-peer",
	name: "linked-fork",
	// The notice names a peer by the title its row shows.
	displayName: "Linked fork",
	conversationId: source.conversationId,
};
const availability = vi.fn();

function Harness() {
	const agent = useStore((state) =>
		state.agents.find((item) => item.id === source.id),
	);
	const panelId = `agent:${source.id}`;
	const recoveryRequest = useManagedRecoveryRequest(
		panelId,
		agent?.runtimeBinding,
	);
	return (
		<AgentExitedSessionSurface
			agentId={source.id}
			panelId={panelId}
			recoveryRequest={recoveryRequest}
			binding={agent?.runtimeBinding}
			activity="working"
			authoritativeExit={false}
			resuming={false}
			structuredAttachRecoveryVisible={false}
			onRecoveryAvailabilityChange={availability}
		/>
	);
}

beforeEach(() => {
	vi.clearAllMocks();
	mocks.list.mockResolvedValue([
		{ id: "child-conversation", title: "Fork", mtime: 1 },
	]);
	mocks.resume.mockResolvedValue("child-conversation");
	mocks.fresh.mockResolvedValue({});
	useStore.setState({
		agents: [source, peer],
		accounts: [],
		agentActivity: { [source.id]: "working", [peer.id]: "waiting" },
		hmuxSessionMetadata: {},
	});
});
afterEach(cleanup);

function review() {
	act(() => requestManagedRecovery(`agent:${source.id}`));
}

const notice = () =>
	screen.queryByText(
		t("sessions.duplicates.notice", { names: peer.displayName }),
	);

describe("duplicate conversation registration review", () => {
	it.each(["waiting", "exited", undefined] as const)(
		"never covers a live pane for an Agent that saved its conversation and is %s",
		async (peerActivity) => {
			useStore.setState({
				agentActivity: {
					[source.id]: "working",
					...(peerActivity ? { [peer.id]: peerActivity } : {}),
				},
			});
			const { container } = render(<Harness />);
			await act(async () => {});
			expect(container.textContent).toBe("");
			expect(availability).toHaveBeenLastCalledWith(false, false);
			expect(mocks.list).not.toHaveBeenCalled();
			expect(useStore.getState().agents).toEqual([source, peer]);
		},
	);

	it("warns an exited pane about a running peer only", async () => {
		useStore.setState({
			agentActivity: { [source.id]: "exited", [peer.id]: "waiting" },
		});
		render(<Harness />);
		expect(notice()).toBeTruthy();
		const resumeExact = () =>
			screen.getByRole("button", {
				name: t("sessions.recovery.resumeExactConversation"),
			});
		// The saved conversation would be refused, so nothing is preselected.
		await screen.findByRole("combobox");
		expect(resumeExact().hasAttribute("disabled")).toBe(true);
		await act(async () =>
			useStore.setState({
				agentActivity: { [source.id]: "exited", [peer.id]: "exited" },
			}),
		);
		expect(notice()).toBeNull();
		expect(resumeExact().hasAttribute("disabled")).toBe(false);
	});

	it("gives the live pane back when a person cancels the review", async () => {
		const { container } = render(<Harness />);
		review();
		expect(notice()).toBeTruthy();
		expect(screen.getByText(t("sessions.duplicates.repairEffect"))).toBeTruthy();
		fireEvent.click(screen.getByRole("button", { name: t("common.cancel") }));
		await act(async () => {});
		expect(container.textContent).toBe("");
		expect(availability).toHaveBeenLastCalledWith(false, false);
		expect(mocks.resume).not.toHaveBeenCalled();
		expect(mocks.fresh).not.toHaveBeenCalled();
	});

	it("resumes only the conversation a person chose, then leaves the pane", async () => {
		render(<Harness />);
		review();
		const picker = await screen.findByRole("combobox");
		expect(picker.textContent).toBe(t("sessions.exactResume.selectConversation"));
		expect(mocks.resume).not.toHaveBeenCalled();
		chooseSelectValue(picker, "child-conversation");
		fireEvent.click(
			screen.getByRole("button", {
				name: t("sessions.recovery.resumeExactConversation"),
			}),
		);
		await waitFor(() =>
			expect(mocks.resume).toHaveBeenCalledWith({
				agentId: source.id,
				panelId: `agent:${source.id}`,
				target: { kind: "id", id: "child-conversation" },
			}),
		);
		await act(async () =>
			useStore.setState({
				agents: [
					{
						...managedRehostAgentFixture(2),
						conversationId: "child-conversation",
					},
					peer,
				],
			}),
		);
		expect(notice()).toBeNull();
		expect(availability).toHaveBeenLastCalledWith(false, false);
		expect(useStore.getState().agents[1]).toBe(peer);
	});

	it("keeps a failed fresh start actionable without altering either registration", async () => {
		mocks.fresh.mockRejectedValue(new Error("exact source unavailable"));
		render(<Harness />);
		review();
		await screen.findByRole("combobox");
		fireEvent.click(
			screen.getByRole("button", { name: t("common.newConversation") }),
		);
		await screen.findByText(/exact source unavailable/);
		expect(mocks.fresh).toHaveBeenCalledWith(source.id, `agent:${source.id}`);
		expect(useStore.getState().agents).toEqual([source, peer]);
		expect(
			screen
				.getByRole("button", { name: t("common.newConversation") })
				.hasAttribute("disabled"),
		).toBe(false);
	});

	it("discards an old review and pending history results when the source generation changes", async () => {
		let finishHistory!: (
			value: Array<{ id: string; title: string; mtime: number }>,
		) => void;
		mocks.list.mockReturnValue(
			new Promise((resolve) => {
				finishHistory = resolve;
			}),
		);
		const { container } = render(<Harness />);
		review();
		await waitFor(() => expect(mocks.list).toHaveBeenCalledOnce());
		await act(async () =>
			useStore.setState({
				agents: [
					{
						...managedRehostAgentFixture(2),
						conversationId: source.conversationId,
					},
					peer,
				],
			}),
		);
		await act(async () =>
			finishHistory([{ id: "stale-choice", title: "Old history", mtime: 1 }]),
		);
		expect(container.textContent).toBe("");
		expect(mocks.resume).not.toHaveBeenCalled();
		expect(mocks.fresh).not.toHaveBeenCalled();
	});
});
