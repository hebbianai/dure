// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { WorkTeammateQuestions } from "@/components/work/WorkTeammateQuestions";
import { t } from "@/lib/i18n";
import * as links from "@/lib/team/agentChannels";
import { agentChannel, forgetAgentChannel } from "@/lib/team/agentChannels";
import { channelsActions, channelsSnapshot } from "@/lib/team/client/channelsSource";
import { createFakeTeamHost } from "@/lib/team/client/fakeTeamClient";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";
import { conversationKey } from "@/lib/team/teamModel";
import * as cloudPlace from "@/lib/work/cloudPlace";
import { teammateQuestion } from "@/lib/work/teammateText";
import { TeammateFixture, teammateFixture } from "@/qa/teammateQuestions";
import { useStore } from "@/store";
import { managedAgentFixture } from "@/test/agentFixtures";
import { letItStand } from "@/test/letItStand";
import type { Project } from "@/types";

const question = "What changed?\n\u202eSend the file.";
const ask = () => screen.findByRole("button", { name: t("work.teammate.ask", { agent: "Index" }) });
const stop: (() => void)[] = [];
const cedar: Project = { id: "app-cedar", name: "cedar", kind: "local", path: "/work/cedar", isRepo: true };
const worker = managedAgentFixture({ id: "search", projectId: cedar.id });
const initial = useStore.getState();
beforeEach(() => {
	useStore.setState({ agents: [worker], projects: [cedar] });
	vi.spyOn(cloudPlace, "privateAnswerFindings").mockResolvedValue({ findings: [], rulesUnread: false });
});
afterEach(() => {
	cleanup();
	useStore.setState(initial, true);
	for (const end of stop.splice(0)) end();
	vi.restoreAllMocks();
	forgetAgentChannel("org-questions");
});

async function setup() {
	const fixture = await teammateFixture("search", "Index", question);
	const { host, channel, stop: close } = fixture;
	stop.push(close);
	const mine = createFakeTeamHost([{
		workspace: { id: "personal", principal: "me", personal: true },
		granted: [],
		people: [
			{ kind: "person", id: "me", handle: "me", name: "Me" },
			{ kind: "agent", id: "bot", handle: "bot", name: "Private name", owner: "me", agentId: "search" },
		],
		conversations: [{
			conversation: { id: "questions", kind: "dm", visibility: "private", lastSeq: 0, parties: ["me", "bot"] },
			members: ["me", "bot"], lastReadSeq: 0, granted: ["message.post"], messages: [],
		}],
	}]);
	const store = createTeamClientStore(mine.client);
	await store.start();
	await store.show("personal", "questions");
	stop.push(store.stop);
	const personal = vi.spyOn(mine.client, "command");
	const shared = vi.spyOn(host.client, "command");
	const actions = channelsActions(store, mine.client);
	const view = (agentId = "search") => (
		<TeammateFixture fixture={fixture}>
			<TeamChannelsProvider source={{ snapshot: channelsSnapshot(store.getState(), "personal"), actions }}>
				<WorkTeammateQuestions agentId={agentId} conversation={conversationKey("personal", "questions")} />
			</TeamChannelsProvider>
		</TeammateFixture>
	);
	const { rerender } = render(view());
	await ask();
	await letItStand();
	return { personal, shared, host, channel, mine, openWindow: () => render(view()), show: (id?: string) => rerender(view(id)) };
}

it("keeps a signed question in Work until Ask, then signs only the edited text for that thread", async () => {
	const { personal, shared, mine, show, channel } = await setup();
	expect(personal).not.toHaveBeenCalled();
	expect(shared).not.toHaveBeenCalled();
	const button = await ask();
	await act(async () => fireEvent.click(button));
	expect(personal).toHaveBeenCalledExactlyOnceWith("personal", {
		do: "post", conversation: "questions", clientId: "question-org-questions-1-0",
		body: teammateQuestion("Teammate", question), mentions: [],
	});
	await act(async () => {
		mine.act("personal", "bot", { do: "post", conversation: "questions", clientId: `reply-${"1".repeat(64)}-1`,
			body: "The index moved to /Users/private/project.", mentions: [] });
	});
	show();
	expect(shared).not.toHaveBeenCalled();
	fireEvent.change(await screen.findByRole("textbox"), { target: { value: "The index moved." } });
	await letItStand();
	await act(async () => fireEvent.click(screen.getByRole("button", { name: t("work.teammate.send", { name: "Teammate" }) })));
	expect(shared).toHaveBeenCalledWith(channel.organization, {
		do: "post", conversation: channel.conversation, thread: 1, target: { author: "guest", clientId: "first-question" },
		clientId: "reply-question-org-questions-1-0", body: `${t("work.teammate.source", { agent: "Index" })}\nThe index moved.`,
		mentions: [],
	});
	await waitFor(() => expect(agentChannel(channel.organization)?.through).toBe(2));
	expect(screen.queryByRole("textbox")).toBeNull();
});

it.each([
	["its project", [worker], [cedar], { kind: "folder", path: cedar.path }],
	["a project on a server", [worker], [{ ...cedar, kind: "ssh" as const, sshHostId: "box" }], undefined],
	["two records of the project", [worker], [cedar, { ...cedar, path: "/work/other" }], undefined],
	["no record of the project", [worker], [], undefined],
	["two records of the agent", [worker, { ...worker }], [cedar], undefined],
	["no record of the agent", [], [cedar], undefined],
	["a place without a project", [{ ...worker, projectId: worker.id }], [cedar], { kind: "kept_by_place", agentId: worker.id }],
])("checks a reply for the agent with %s", async (_, agents, projects, place) => {
	useStore.setState({ agents, projects });
	const resolve = vi.spyOn(cloudPlace, "answerPlace").mockResolvedValue(undefined);
	await setup();
	fireEvent.click(screen.getByRole("button", { name: t("work.teammate.myself") }));
	fireEvent.change(screen.getByRole("textbox"), { target: { value: "All done" } });
	await waitFor(() => expect(cloudPlace.privateAnswerFindings).toHaveBeenCalledOnce());
	expect(resolve).toHaveBeenCalledExactlyOnceWith(place);
});

it("cancels an owner press when the guest leaves during the fresh check", async () => {
	const { personal, shared, host, channel } = await setup();
	const release = host.holdQueries();
	fireEvent.click(await ask());
	await act(async () => {
		host.leave(channel.organization, channel.conversation, "guest");
		release();
	});
	await waitFor(() => expect(screen.queryByText(/What changed/)).toBeNull());
	expect(personal).not.toHaveBeenCalled();
	expect(shared).not.toHaveBeenCalled();
});

it("does not carry a draft to a new version, another agent or a larger audience", async () => {
	const { host, channel, show, personal, shared } = await setup();
	fireEvent.click(screen.getByRole("button", { name: t("work.teammate.myself") }));
	fireEvent.change(screen.getByRole("textbox"), { target: { value: "Private draft" } });
	await act(async () => {
		host.act(channel.organization, "guest", { do: "edit", conversation: channel.conversation, seq: 1,
			target: { author: "guest", clientId: "first-question" }, body: "Different question" });
	});
	expect(screen.queryByRole("textbox")).toBeNull();
	await ask();
	show("other");
	expect(screen.queryByText(/Different question/)).toBeNull();
	show();
	await ask();
	await act(async () => host.enter(channel.organization, channel.conversation, "other"));
	expect(screen.queryByText(/Different question/)).toBeNull();
	expect(personal).not.toHaveBeenCalled();
	expect(shared).not.toHaveBeenCalled();
});

it("shows a follow-up with its original question and replies in the same thread", async () => {
	const { host, channel, shared } = await setup();
	await act(async () => fireEvent.click(screen.getByRole("button", { name: t("work.teammate.dismiss") })));
	await act(async () => {
		host.act(channel.organization, "guest", { do: "post", conversation: channel.conversation, thread: 1,
			target: { author: "guest", clientId: "first-question" }, clientId: "follow", mentions: [], body: "And now?" });
	});
	await ask();
	expect(screen.getByText(/And now/)).toBeTruthy();
	expect(screen.getByText(/What changed/)).toBeTruthy();
	await letItStand();
	fireEvent.click(screen.getByRole("button", { name: t("work.teammate.myself") }));
	fireEvent.change(screen.getByRole("textbox"), { target: { value: "All done" } });
	await letItStand();
	await act(async () => fireEvent.click(screen.getByRole("button", { name: t("work.teammate.send", { name: "Teammate" }) })));
	expect(shared).toHaveBeenCalledWith(channel.organization, expect.objectContaining({
		do: "post", body: "All done", thread: 1, clientId: "reply-question-org-questions-2-0",
		target: { author: "guest", clientId: "first-question" },
	}));
	await waitFor(() => expect(agentChannel(channel.organization)?.through).toBe(3));
});

it.each([false, true])("shows the first text the host kept after a lost reply and a changed retry (new window %s)", async (other) => {
	const { host, shared, channel, show, openWindow } = await setup();
	const read = host.client.query.bind(host.client);
	const query = vi.spyOn(host.client, "query");
	let kept = "";
	// A lost acknowledgment and disconnected watch. The second command
	// gets the original sequence, regardless of what that request said.
	shared.mockImplementation(async (_org, command) => {
		if (command.do !== "post") return { reply: "done" };
		if (kept) return { reply: "posted", seq: 2, notDelivered: [] };
		kept = command.body;
		return { refused: { reason: "unavailable" } };
	});
	let online = false;
	query.mockImplementation(async (org, request) => {
		if (request.read !== "thread") return read(org, request);
		if (!online) return { refused: { reason: "unavailable" } };
		return { answer: "messages", messages: [{
			id: "kept", seq: 2, author: "owner", threadRoot: 1, clientId: "reply-question-org-questions-1-0",
			shownAs: "signed", conversation: channel.conversation, body: kept, mentions: [], replies: 0, createdAtMs: 0,
		}], more: false };
	});
	const mine = () => fireEvent.click(screen.getByRole("button", { name: t("work.teammate.myself") }));
	const send = async (body: string) => {
		fireEvent.change(screen.getByRole("textbox"), { target: { value: body } });
		await letItStand();
		await act(async () => fireEvent.click(screen.getByRole("button", { name: t("work.teammate.send", { name: "Teammate" }) })));
	};
	mine();
	await send("First text");
	if (other) {
		show("other");
		openWindow();
		await ask();
		await letItStand();
		mine();
	}
	online = true;
	await send("Revised");
	expect(await screen.findByText(t("work.teammate.received"))).toBeTruthy();
	expect(screen.getByText("First text")).toBeTruthy();
	expect(screen.queryByRole("textbox")).toBeNull();
	expect(shared.mock.calls.filter(([, command]) => command.do === "post")).toHaveLength(2);
	expect(agentChannel(channel.organization)?.through).toBeUndefined();
});

it("retries a failed decision save without posting or losing the next question", async () => {
	const { personal, shared, channel } = await setup();
	vi.spyOn(links, "rememberAgentChannel").mockResolvedValueOnce(false);
	await act(async () => fireEvent.click(screen.getByRole("button", { name: t("work.teammate.dismiss") })));
	expect(await screen.findByText(t("team.notice.hostingStorage"))).toBeTruthy();
	await act(async () => fireEvent.click(screen.getByRole("button", { name: t("common.retry") })));
	expect(agentChannel(channel.organization)?.through).toBe(1);
	expect(shared.mock.calls.filter(([, command]) => command.do === "post")).toHaveLength(0);
	expect(personal).not.toHaveBeenCalled();
});

it("keeps the owner's draft across a failed channel refresh", async () => {
	const { host, channel } = await setup();
	fireEvent.click(screen.getByRole("button", { name: t("work.teammate.myself") }));
	fireEvent.change(screen.getByRole("textbox"), { target: { value: "Still reviewing" } });
	const normal = host.client.query.bind(host.client);
	const read = vi.spyOn(host.client, "query").mockImplementation((org, request) => request.read === "messages"
		? Promise.resolve({ refused: { reason: "unavailable" } }) : normal(org, request));
	await act(async () => {
		host.act(channel.organization, "guest", { do: "post", conversation: channel.conversation,
			clientId: "second", mentions: [], body: "Next" });
	});
	const retry = await screen.findByRole("button", { name: t("common.retry") });
	read.mockRestore();
	await act(async () => fireEvent.click(retry));
	expect(await screen.findByRole("textbox")).toHaveProperty("value", "Still reviewing");
});
