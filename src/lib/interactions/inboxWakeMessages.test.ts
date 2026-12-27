import { describe, expect, it } from "vitest";
import workMessages from "../../../crates/dure-app/testdata/work-message-v1.json";
import {
	type InboxWakeMessageFacts,
	showInboxMessage,
	showInboxWake,
} from "@/lib/interactions/inboxWakeMessages";

/** What an agent is given for a message its person sent in Work. */
const workMessage = (name: string) => {
	const found = workMessages.messages.find((entry) => entry.case === name);
	if (!found) throw new Error(`no work message: ${name}`);
	return found.prompt;
};

const names = (id: string) => (id === "agent-lead" ? "lead" : undefined);

function shown(overrides: Partial<InboxWakeMessageFacts>) {
	return showInboxMessage(
		{
			interactionId: "message.1",
			title: "Review the plan",
			text: "Please review it.",
			...overrides,
		},
		names,
	);
}

describe("a message an inbox wake told its agent about, in no app's words", () => {
	it("types its sender for each client to word", () => {
		expect(shown({ agentId: "agent-lead" }).sender).toEqual({
			kind: "agent",
			name: "lead",
		});
		expect(
			shown({ agentId: "agent-gone", title: "[dure send · from old-name]" })
				.sender,
		).toEqual({ kind: "agent", name: "old-name" });
		expect(shown({ label: "nightly" }).sender).toEqual({
			kind: "label",
			label: "nightly",
		});
		expect(shown({ agentId: "agent-gone" }).sender).toEqual({
			kind: "unnamed_agent",
		});
		const remote = { profileId: "build-box", agentId: "agent-remote-1" };
		expect(shown({ label: "an agent on build-box", remote }).sender).toEqual({
			kind: "remote",
			remote,
		});
		expect(shown({}).sender).toBeUndefined();
	});

	it("leaves the title empty when nothing names the message, for the client's own words", () => {
		expect(shown({ title: "", text: "" })).toEqual({
			key: "message.1",
			title: "",
			text: "",
		});
	});

	it("shows a one-message wake's first message, and a digest's every one", () => {
		const told = ["a", "b"].map((id) => ({
			interactionId: id,
			title: id,
			text: "",
		}));
		expect(showInboxWake(1, told, names).messages).toHaveLength(1);
		expect(
			showInboxWake(5, told, names).messages.map(({ key }) => key),
		).toEqual(["a", "b"]);
		expect(showInboxWake(1, undefined, names)).toEqual({
			count: 1,
			messages: [],
		});
	});

	it("opens a message sent in Work onto the person's words and files, never Dure's instructions", () => {
		const { title, text } = shown({
			label: "a channel mention",
			title: "The user wrote to you in a direct conversation",
			text: workMessage("files sent with the words"),
		});
		expect(title).toBe("The user wrote to you in a direct conversation");
		expect(text).toBe("The plan\n\n- plan.png\n- notes 1.md");
	});
});
