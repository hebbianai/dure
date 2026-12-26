// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { terminalInputMarker } from "@/lib/terminal/interaction/terminalInputMarker";
import { personIsWriting } from "@/lib/workspace/window/personIsWriting";
import { useStore } from "@/store";

const PLACE = "work:new-agent";
const agent = {
	agentId: "agent",
	backendProfileId: "backend",
	interactionSessionId: "session",
};

function field(value: string, attributes: Record<string, string> = {}) {
	const textarea = document.createElement("textarea");
	for (const [name, text] of Object.entries(attributes))
		textarea.setAttribute(name, text);
	textarea.value = value;
	document.body.appendChild(textarea);
	return textarea;
}

describe("whether a restart would cut the person off (#4105)", () => {
	let now = 1_000_000;
	beforeEach(() => {
		// Each test starts long after the last key of the one before it.
		now += 1_000_000;
		vi.spyOn(performance, "now").mockImplementation(() => now);
	});
	afterEach(() => {
		document.body.replaceChildren();
		useComposerDrafts.setState({ drafts: new Map() });
		useStore.setState({ chatDrafts: {}, diffComments: {}, fileDrafts: {} });
		vi.restoreAllMocks();
	});

	it("is no for an idle window", () => {
		expect(personIsWriting()).toBe(false);
	});

	it.each(["keydown", "input"])(
		"is yes for ten seconds after a %s in a text field or a terminal",
		(type) => {
			const terminal = field("", terminalInputMarker);
			terminal.dispatchEvent(new Event(type, { bubbles: true }));
			now += 9_000;
			expect(personIsWriting()).toBe(true);
			now += 1_000;
			expect(personIsWriting()).toBe(false);
		},
	);

	it("does not take the key that pressed a button for typing", () => {
		const button = document.body.appendChild(document.createElement("button"));
		button.dispatchEvent(
			new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
		);
		expect(personIsWriting()).toBe(false);
	});

	it("is yes while a Chat or a message box holds unsent words, also off screen", () => {
		useStore
			.getState()
			.updateChatDraft(agent, (draft) => ({ ...draft, text: "half a thought" }));
		expect(personIsWriting()).toBe(true);
		useStore.getState().updateChatDraft(agent, (draft) => ({ ...draft, text: "" }));
		expect(personIsWriting()).toBe(false);

		useComposerDrafts.getState().change(PLACE, () => ({ body: "hello" }));
		expect(personIsWriting()).toBe(true);
		useComposerDrafts.getState().change(PLACE, () => ({ body: "" }));
		expect(personIsWriting()).toBe(false);
	});

	it("is yes for the unsaved edits of a closed file and for review comments not sent yet", () => {
		useStore.getState().setFileDraft("local:local:/repo/a.ts", "edited");
		expect(personIsWriting()).toBe(true);
		useStore.getState().setFileDraft("local:local:/repo/a.ts", null);
		expect(personIsWriting()).toBe(false);

		const comment = { id: "c", body: "why?" };
		useStore.setState({ diffComments: { agent: [comment as never] } });
		expect(personIsWriting()).toBe(true);
		useStore.setState({
			diffComments: { agent: [{ ...comment, sentAt: 1 } as never] },
		});
		expect(personIsWriting()).toBe(false);
	});
});
