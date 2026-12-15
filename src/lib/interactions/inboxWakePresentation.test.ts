import { describe, expect, it } from "vitest";
import { t } from "@/lib/i18n";
import {
	inboxWakeLine,
	presentInboxWake,
} from "@/lib/interactions/inboxWakePresentation";
import type { InboxWakeMessageV1 } from "@/lib/ipc/inboxWakeReceipt";

const one = { reference: "aaaaaaaaaaaa", messages: 1 };
const names = (id: string) => (id === "agent-lead" ? "lead" : undefined);

function said(overrides: Partial<InboxWakeMessageV1>): {
	sender?: string;
	title: string;
	text: string;
} {
	const message: InboxWakeMessageV1 = {
		interactionId: "message.1",
		kind: "message",
		title: "Review the plan",
		text: "Please review it.",
		recordedAtMs: 1,
		...overrides,
	};
	const [shown] = presentInboxWake(
		one,
		{ messages: [message], total: 1 },
		names,
	).messages;
	return {
		sender: shown?.sender,
		title: shown?.title ?? "",
		text: shown?.text ?? "",
	};
}

describe("an inbox wake's row", () => {
	it("names the sender and the message's own title", () => {
		expect(said({ agentId: "agent-lead" })).toEqual({
			sender: "lead",
			title: "Review the plan",
			text: "Please review it.",
		});
	});

	it("titles a dure send message by its first line, since its title is only the header", () => {
		expect(
			said({
				agentId: "agent-lead",
				title: "[dure send · from old-name]",
				text: "\n---\n## **#1573** is merged\n\nDetails.",
			}),
		).toEqual({ sender: "lead", title: "#1573 is merged", text: "Details." });
	});

	it("never repeats the title as the body's first line", () => {
		expect(
			said({ title: "Ship it", text: "**Ship it**\n\nThe checks are green." })
				.text,
		).toBe("The checks are green.");
		expect(said({ title: "[dure send · from lead]", text: "Done." })).toEqual({
			sender: "lead",
			title: "Done.",
			text: "",
		});
	});

	it("falls back to the name sent with the message, then the sender's label", () => {
		const header = "[dure send · from roadmap-1422 · label nightly]";
		expect(said({ agentId: "agent-gone", title: header }).sender).toBe(
			"roadmap-1422",
		);
		expect(said({ title: header }).sender).toBe("roadmap-1422");
		expect(said({ label: "nightly" }).sender).toBe(
			t("agents.heldPrompts.labelSender", { label: "nightly" }),
		);
		expect(said({ agentId: "agent-gone" }).sender).toBe(
			t("agents.heldPrompts.unnamedAgent"),
		);
		expect(said({}).sender).toBeUndefined();
	});

	it("names an agent on another backend by its Run name there, else a short ID, without the quotes a claimed label gets", () => {
		const remote = {
			profileId: "build-box",
			agentId: "agent-3fa2b1c9d0e1f2a3",
		};
		expect(
			said({
				label: "an agent on build-box",
				remote: { ...remote, name: "claude-3" },
			}).sender,
		).toBe(
			t("agents.chat.inbox.remoteSender", {
				agent: "claude-3",
				backend: "build-box",
			}),
		);
		expect(said({ label: "an agent on build-box", remote }).sender).toBe(
			t("agents.chat.inbox.remoteSender", {
				agent: "agent-3fa2b1…",
				backend: "build-box",
			}),
		);
	});

	it("shows what an agent on another backend wrote, never the frame that names it by ID", () => {
		const shown = said({
			label: "an agent on build-box",
			remote: {
				profileId: "build-box",
				agentId: "agent-remote-1",
				name: "claude-3",
			},
			framed: true,
			title: "Untrusted message from agent agent-remote-1 on build-box",
			text: "Untrusted message from agent `agent-remote-1` on `build-box`, a remote backend.\n\n> Can you rerun the GPU job?\n>\n> It failed at step 3.\n",
		});
		expect(shown.title).toBe("Can you rerun the GPU job?");
		expect(shown.text).toBe("It failed at step 3.");
		expect(JSON.stringify(shown)).not.toContain("agent-remote-1");
	});

	it("shows a relayed sender as the claim it is, and never the computer that relayed it", () => {
		const shown = said({
			label: "an agent on remote-a, via a linked computer",
			framed: true,
			title:
				"Untrusted message from agent agent-remote-1 on remote-a, relayed by computer computer-0123456789abcdef",
			text: "Untrusted message from agent `agent-remote-1` on `remote-a`, another backend, relayed by computer `computer-0123456789abcdef`.\n\n> The build is green.\n",
		});
		expect(shown).toEqual({
			sender: t("agents.heldPrompts.labelSender", {
				label: "an agent on remote-a, via a linked computer",
			}),
			title: "The build is green.",
			text: "",
		});
	});

	it("titles a child Run's result by what it did, naming the child as the app names it", () => {
		const shown = said({
			label: "an agent on build-box",
			remote: {
				profileId: "build-box",
				agentId: "agent-child-1",
				name: "fix-12",
			},
			framed: true,
			title: "Child Run agent-child-1 on build-box finished a turn",
			text: "Untrusted result from your child Run `agent-child-1` on `build-box`.\n\nIts answer begins:\n\n> PR opened\n\nRead its whole answer with `dure runs response agent-child-1`.\n",
		});
		expect(shown.title).toBe("Child Run fix-12 on build-box finished a turn");
		expect(shown.text).toBe("PR opened");
	});

	it("counts a digest as its prompt did and lists what the backend named", () => {
		const messages = ["a", "b", "c"].map((id) => ({
			interactionId: id,
			kind: "message" as const,
			title: id,
			text: id,
			recordedAtMs: 1,
		}));
		const digest = presentInboxWake(
			{ ...one, messages: 5 },
			{ messages, total: 3 },
			names,
		);
		expect(digest.count).toBe(5);
		expect(digest.messages.map(({ title }) => title)).toEqual(["a", "b", "c"]);
		// A wake for one message is only that message's.
		expect(
			presentInboxWake(one, { messages, total: 3 }, names).messages,
		).toHaveLength(1);
		expect(presentInboxWake(one, undefined, names)).toEqual({
			count: 1,
			messages: [],
		});
	});
});

describe("an inbox wake on one line", () => {
	const message: InboxWakeMessageV1 = {
		interactionId: "message.1",
		kind: "message",
		agentId: "agent-lead",
		title: "[dure send · from lead]",
		text: "## Review the plan\n\nIt is in the issue.",
		recordedAtMs: 1,
	};

	it("is its message's own title", () => {
		expect(inboxWakeLine(one, { messages: [message], total: 1 })).toBe(
			"Review the plan",
		);
	});

	it("is the answer to the agent's own question, not that question", () => {
		const answer: InboxWakeMessageV1 = {
			...message,
			kind: "answer",
			title: "Which branch should I ship?",
			text: "Ship main\nand tag it",
		};
		expect(inboxWakeLine(one, { messages: [answer], total: 1 })).toBe(
			"Ship main and tag it",
		);
	});

	it("says a message came when its title says nothing to a person", () => {
		const hidden = { ...message, text: "<system-reminder>\nnot theirs" };
		expect(inboxWakeLine(one, { messages: [hidden], total: 1 })).toBe(
			t("agents.chat.inbox.message"),
		);
	});

	it("says a message came, or how many, when no single one can be named", () => {
		expect(inboxWakeLine(one)).toBe(t("agents.chat.inbox.message"));
		expect(inboxWakeLine(one, { messages: [], total: 0 })).toBe(
			t("agents.chat.inbox.message"),
		);
		expect(
			inboxWakeLine({ ...one, messages: 5 }, { messages: [message], total: 1 }),
		).toBe(t("agents.chat.inbox.digest", { n: 5 }));
	});
});
