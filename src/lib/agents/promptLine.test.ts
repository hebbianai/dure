import { describe, expect, it } from "vitest";
import { buildPromptWithAttachments } from "@/lib/agents/attachmentPrompt";
import { formatDureSendHeader } from "@/lib/agents/dureSendHeader";
import { lastPrompt, promptLine } from "@/lib/agents/promptLine";
import { t } from "@/lib/i18n";
import { cutNoticeWith } from "@/test/cutNoticeFixture";
import workMessages from "../../../crates/dure-app/testdata/work-message-v1.json";

describe("promptLine", () => {
	it("shows a dure send message's own words, whoever sent it", () => {
		for (const sender of [
			{},
			{ agentName: "lead" },
			{ agentName: "lead", label: "nightly" },
			{ label: "nightly" },
		]) {
			const header = formatDureSendHeader(sender);
			expect(promptLine(`${header} Check the changelog links.`)).toBe(
				"Check the changelog links.",
			);
			expect(promptLine(`${header}\n\n## Review\nthe plan`)).toBe(
				"## Review the plan",
			);
		}
	});

	it("shows a message Dure gave its agent again by the message's own words", () => {
		const header = formatDureSendHeader({ agentName: "lead" });
		expect(promptLine(cutNoticeWith("Check the changelog links."))).toBe(
			"Check the changelog links.",
		);
		expect(promptLine(cutNoticeWith(`${header} Check the changelog links.`))).toBe(
			"Check the changelog links.",
		);
	});

	it("shows a message sent in Work by the person's words", () => {
		const [direct] = workMessages.messages;
		expect(promptLine(direct.prompt)).toBe("Which one?");
	});

	it.each(workMessages.messages.filter((message) => message.case.startsWith("a reply")))(
		"previews only the new words of $case",
		({ prompt, preview }) => {
			expect(promptLine(prompt)).toBe(preview);
			expect(lastPrompt([{ role: "user", text: prompt }])).toEqual({ kind: "line", line: preview });
		},
	);

	it("keeps a header the person wrote about", () => {
		const text = "why does it say [dure send · unregistered] here?";
		expect(promptLine(text)).toBe(text);
	});

	it("keeps the person's words without the images they attached", () => {
		expect(promptLine("[Image #1] the fourth bar is off")).toBe(
			"the fourth bar is off",
		);
		expect(promptLine("not that, [Image #2] [Image #3] this phone")).toBe(
			"not that, this phone",
		);
		expect(
			promptLine(
				buildPromptWithAttachments("compare it with the diagram", ["/a/1.png"]),
			),
		).toBe("compare it with the diagram");
	});

	it("says how many images a prompt of only images held, sent by an agent or a person", () => {
		expect(promptLine("[Image #5]")).toBe(t("agents.chat.image.label"));
		expect(
			promptLine(
				buildPromptWithAttachments("[dure send · from lead] [Image #6]", [
					"/a/1.png",
				]),
			),
		).toBe(t("agents.chat.image.count", { count: 2 }));
	});

	it("names the files a prompt of only files held, and counts no file as an image", () => {
		expect(
			promptLine(
				buildPromptWithAttachments("", ["/a/0-build.log", "/a/1-trace.json"]),
			),
		).toBe("0-build.log, 1-trace.json");
		expect(
			promptLine(
				buildPromptWithAttachments("", ["/a/0-shot.png", "/a/1-build.log"]),
			),
		).toBe(t("agents.chat.image.label"));
	});

	it("is one line of at most 200 characters, and empty when nothing is said", () => {
		expect(promptLine("  run\nthe tests\n")).toBe("run the tests");
		expect(promptLine("word ".repeat(100))).toHaveLength(200);
		expect(promptLine("")).toBe("");
		expect(
			promptLine("<task-notification><task-id>one</task-id>"),
		).toBe("");
	});
});

describe("lastPrompt", () => {
	const prompt = (text: string) => ({ role: "user" as const, text });
	const wake = {
		...prompt("Dure inbox message: 02cd4ff143f1\nRead it."),
		origin: {
			kind: "inbox_wake" as const,
			reference: "02cd4ff143f1",
			messages: 1,
		},
	};

	it("is the newest prompt that says something", () => {
		expect(
			lastPrompt([
				prompt("Earlier prompt"),
				prompt("[dure send · from lead] Analyze the image"),
				prompt("<task-notification><task-id>one</task-id>"),
			]),
		).toEqual({ kind: "line", line: "Analyze the image" });
		expect(lastPrompt([])).toBeUndefined();
		expect(lastPrompt([prompt(" ")])).toBeUndefined();
	});

	it("is the inbox wake Dure typed, by its origin and never its words", () => {
		expect(lastPrompt([prompt("Earlier prompt"), wake])).toEqual({
			kind: "inbox_wake",
			wake: wake.origin,
		});
		expect(lastPrompt([wake, prompt("Never mind")])).toEqual({
			kind: "line",
			line: "Never mind",
		});
		expect(lastPrompt([prompt(wake.text)])?.kind).toBe("line");
	});

	it("is never a compaction's summary", () => {
		const summary = {
			...prompt("This session is being continued."),
			origin: { kind: "conversation_summary" as const },
		};
		expect(lastPrompt([prompt("Fix the menu"), summary])).toEqual({
			kind: "line",
			line: "Fix the menu",
		});
	});
});
