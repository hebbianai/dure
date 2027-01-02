// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { TeamFlowsProvider } from "@/components/team/flows/TeamFlowsContext";
import { WorkTeammateAccess } from "@/components/work/WorkTeammateAccess";
import { t } from "@/lib/i18n";
import { forgetAgentChannel } from "@/lib/team/agentChannels";
import type { TeamMember, TeamOpenInvite, TeamWaitingJoin } from "@/lib/team/flows/flowsModel";
import { useTeamFlowsView } from "@/lib/team/flows/flowsViewStore";
import { createFakeTeamFlows } from "@/qa/teamFlowsFixture";

vi.mock("@/lib/team/agentChannels", () => ({ forgetAgentChannel: vi.fn() }));
afterEach(() => {
	cleanup();
	useTeamFlowsView.getState().close();
	vi.clearAllMocks();
});

const channel = { agentId: "search", agentName: "Index", organization: "team", conversation: "questions" };
const owner: TeamMember = { principal: "me", displayName: "Me", handle: "me", role: "owner", you: true };
const member: TeamMember = { principal: "guest", displayName: "Guest", handle: "guest", role: "member", you: false };
const link: TeamOpenInvite = { key: "key", role: "member", conversations: ["questions"], expiresAtMs: Date.now() + 60_000 };
const join: TeamWaitingJoin = { ...member, stage: "ready", looksLike: [], expiresAtMs: link.expiresAtMs };
const other = { ...link, key: "other", conversations: ["another"] };
const stop = () => screen.getByRole("button", { name: t("team.flows.inviteAgent.stop", { name: "Guest" }) });

function setup(invites: TeamOpenInvite[], waiting: TeamWaitingJoin[], guest?: TeamMember, resume = false) {
	const fake = createFakeTeamFlows("start", { onWorkspace() {}, onGone() {} });
	const actions = fake.actions;
	const cancel = vi.spyOn(actions, "cancelInvite").mockResolvedValue({ taken: true });
	const refuse = vi.spyOn(actions, "refuse").mockResolvedValue({ taken: true });
	const remove = vi.spyOn(actions, "removeMember").mockResolvedValue({ taken: true });
	const snapshot = {
		...fake.getSnapshot(),
		workspaces: [{ id: "team", name: "Questions", role: owner.role, manages: true, members: guest ? [owner, guest] : [owner] }],
		invites: new Map([["team", invites]]),
		waiting: new Map([["team", waiting]]),
	};
	const release = vi.fn();
	const followWaiting = vi.fn(() => release);
	const view = render(
		<TeamFlowsProvider source={{ snapshot, actions, followWaiting }}>
			<WorkTeammateAccess channel={channel} guest={guest} resume={resume}>Question</WorkTeammateAccess>
		</TeamFlowsProvider>,
	);
	return { cancel, refuse, remove, followWaiting, release, view };
}

it("withdraws the channel link while an unrelated invite waits and stops following on unmount", async () => {
	const { cancel, refuse, followWaiting, release, view } = setup(
		[link, { ...other, expiresAtMs: link.expiresAtMs + 1 }], [{ ...join, expiresAtMs: link.expiresAtMs + 1 }],
	);
	expect(followWaiting).toHaveBeenCalledExactlyOnceWith("team");
	expect(screen.queryByText("Question")).toBeNull();
	await act(async () => fireEvent.click(screen.getByRole("button", { name: t("team.flows.inviteAgent.withdraw") })));
	expect(cancel).toHaveBeenCalledExactlyOnceWith("team", "key");
	expect(refuse).not.toHaveBeenCalled();
	expect(forgetAgentChannel).toHaveBeenCalledExactlyOnceWith("team");
	view.unmount();
	expect(release).toHaveBeenCalledOnce();
});

it("offers the existing waiting dialog and directly refuses a pending join", async () => {
	const { cancel, refuse, remove } = setup([link], [join]);
	expect(screen.getByText(t("team.flows.waiting.title", { name: "Index" }))).toBeTruthy();
	fireEvent.click(screen.getByRole("button", { name: `${t("team.flows.waiting.admit")}…` }));
	expect(useTeamFlowsView.getState().dialog).toEqual({ kind: "waiting", organization: "team" });
	useTeamFlowsView.getState().close();
	await act(async () => fireEvent.click(stop()));
	expect(refuse).toHaveBeenCalledExactlyOnceWith("team", "guest");
	expect(cancel).not.toHaveBeenCalled();
	expect(remove).not.toHaveBeenCalled();
	expect(forgetAgentChannel).toHaveBeenCalledExactlyOnceWith("team");
});

it("leaves a waiting join that could belong to another invite to the workspace", () => {
	setup([link, other], [join]);
	expect(screen.queryByRole("button")).toBeNull();
});

it("never offers an old channel with previous messages to another guest", () => {
	setup([], []);
	expect(screen.queryByRole("button")).toBeNull();
});

it("offers to resume the same workspace after an invite cancellation", () => {
	setup([], [], undefined, true);
	fireEvent.click(screen.getByRole("button", { name: t("team.flows.invite.make") }));
	expect(useTeamFlowsView.getState().dialog).toEqual({ kind: "resumeAgent", setup: channel });
});

it("hides the question while removing a member and keeps access if the owner cancels", async () => {
	const { remove, followWaiting } = setup([other], [{ ...join, principal: "someone-else" }], member);
	expect(followWaiting).not.toHaveBeenCalled();
	expect(screen.getByText(t("team.flows.inviteAgent.active", { name: "Guest", agent: "Index" }))).toBeTruthy();
	expect(screen.getByText("Question")).toBeTruthy();
	remove.mockResolvedValueOnce({ taken: false, notice: { reason: "presence.cancelled" } });
	fireEvent.click(stop());
	expect(screen.queryByText("Question")).toBeNull();
	expect(await screen.findByRole("status")).toBeTruthy();
	expect(screen.getByText("Question")).toBeTruthy();
	expect(forgetAgentChannel).not.toHaveBeenCalled();
	await act(async () => fireEvent.click(stop()));
	expect(remove).toHaveBeenLastCalledWith("team", "guest");
	expect(forgetAgentChannel).toHaveBeenCalledExactlyOnceWith("team");
});
