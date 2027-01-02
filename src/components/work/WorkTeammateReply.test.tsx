// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { WorkTeammateReply } from "@/components/work/WorkTeammateReply";
import { t } from "@/lib/i18n";
import { openTeamConversation } from "@/lib/team/openTeamConversation";
import { conversationKey, type TeamMessage, type TeamUnsent } from "@/lib/team/teamModel";

vi.mock("@/lib/team/openTeamConversation", () => ({ openTeamConversation: vi.fn() }));
afterEach(() => {
	cleanup();
	vi.clearAllMocks();
});

const conversation = conversationKey("team", "private");
const question: TeamMessage = {
	id: "root", seq: 3, conversation: "private", clientId: "ask", author: "guest",
	body: "When?", mentions: [], replies: 0, createdAtMs: 0, shownAs: "signed",
};
const reply: TeamMessage = {
	...question, id: "answer", seq: 4, threadRoot: 3, author: "owner", clientId: "reply-3", body: "Soon",
};
const kept: TeamUnsent = { change: "post", thread: 3, message: reply.clientId, body: reply.body };

it.each([undefined, 1])("leaves a retained answer to its thread until the owner’s signed post arrives (parent %s)", (threadRoot) => {
	const root = threadRoot ?? question.seq;
	const pending = { ...kept, thread: root };
	const answer = { ...reply, threadRoot: root };
	const onSent = vi.fn();
	const release = vi.fn();
	const actions = { show: vi.fn(() => release) };
	const pane = (messages: TeamMessage[], unsent: TeamUnsent[]) => (
		<WorkTeammateReply
			team={{ snapshot: {
				messages: new Map([[conversation, messages]]), unsent: new Map([[conversation, unsent]]),
			}, actions }}
			conversation={conversation} owner="owner" question={{ ...question, threadRoot }} clientId={reply.clientId} sent={{ clientId: reply.clientId, expected: reply.body }} onSent={onSent}
		>
			<textarea aria-label="Draft" />
		</WorkTeammateReply>
	);
	const view = render(pane([], [{ ...pending, thread: 7 }, { ...pending, message: "another" }]));
	expect(screen.getByRole("textbox")).toBeTruthy();
	view.rerender(pane([
		{ ...answer, author: "guest" }, { ...answer, shownAs: "agent" },
		{ ...answer, threadRoot: 7 }, { ...answer, clientId: "another" },
	], [pending]));
	expect(screen.queryByRole("textbox")).toBeNull();
	expect(onSent).not.toHaveBeenCalled();
	fireEvent.click(screen.getByRole("button", { name: t("team.thread.title") }));
	expect(openTeamConversation).toHaveBeenCalledExactlyOnceWith({
		organization: "team", conversation: "private", thread: root,
	});
	view.rerender(pane([answer], [pending]));
	view.rerender(pane([answer], []));
	expect(screen.queryByRole("textbox")).toBeNull();
	expect(onSent).toHaveBeenCalledTimes(1);
	expect(actions.show).toHaveBeenCalledExactlyOnceWith(conversation, root);
	view.unmount();
	expect(release).toHaveBeenCalledOnce();
});
