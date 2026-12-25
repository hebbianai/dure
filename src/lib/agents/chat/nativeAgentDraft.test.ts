import { describe, expect, it } from "vitest";
import {
	nativeAgentDraftAfterSend,
	nativeAgentPromptText,
} from "@/lib/agents/chat/nativeAgentDraft";

describe("the draft after a native send", () => {
	it("keeps only the text another Agent's composer handed over while it was sent", () => {
		const sent = { text: "hello", attachments: [] };
		expect(
			nativeAgentDraftAfterSend(
				{ text: "left unsent\n\nhello", attachments: [] },
				sent,
			).text,
		).toBe("left unsent");
	});

	it("leaves in the draft only what was typed or attached since", () => {
		const shot = { fileName: "shot.png", dataB64: "AQI=" };
		const log = { fileName: "build.log", dataB64: "Aw==" };
		const sent = { text: "Look at this", attachments: [shot] };
		expect(nativeAgentDraftAfterSend(sent, sent)).toEqual({
			text: "",
			attachments: [],
		});
		// The same file read back from storage is still the file sent.
		expect(
			nativeAgentDraftAfterSend(
				{ text: "Look at this", attachments: [{ ...shot }, log] },
				sent,
			),
		).toEqual({ text: "", attachments: [log] });
		expect(
			nativeAgentDraftAfterSend(
				{ text: "Look at this too", attachments: [] },
				sent,
			),
		).toEqual({ text: "Look at this too", attachments: [] });
	});
});

describe("the prompt a native send writes", () => {
	it("is the text as typed, then a reference to each file where the session reads it", () => {
		expect(nativeAgentPromptText("  as typed  ", [])).toBe("  as typed  ");
		expect(
			nativeAgentPromptText("Why does this fail?", [
				"/tmp/dure-drop/0-shot.png",
				"/tmp/dure-drop/1-build.log",
			]),
		).toBe(
			[
				"Why does this fail?",
				"",
				"Read the attached image 1 before starting: /tmp/dure-drop/0-shot.png",
				"Read the attached image 2 before starting: /tmp/dure-drop/1-build.log",
			].join("\n"),
		);
		// Files alone are a prompt.
		expect(nativeAgentPromptText("", ["/tmp/dure-drop/0-shot.png"])).toBe(
			"Read the attached image 1 before starting: /tmp/dure-drop/0-shot.png",
		);
	});
});
