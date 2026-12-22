import { describe, expect, it } from "vitest";
import { chosenTarget, quickDraft, quickQuote, quickTargets } from "@/lib/quickMessage/quickMessageModel";
import type { QuickPromptAgent } from "@/lib/quickMessage/quickMessagePrompt";
import { draftPlace } from "@/lib/team/composerDrafts";
import { conversationKey, type TeamDraftFile } from "@/lib/team/teamModel";
import { writeFirstPlace } from "@/lib/work/sendWriteFirst";
import type { WorkListedRow } from "@/lib/work/workListedRows";
import type { WorkRowBox } from "@/lib/work/workRowBox";

const row = (name: string, more: Partial<WorkListedRow> = {}): WorkListedRow => ({
	key: `local\n${name}`,
	name,
	computer: "This computer",
	profile: "local",
	written: false,
	waits: false,
	agentId: name,
	...more,
});

/** The agent `name` as one whose own composer Work shows. */
const prompt = (name: string, files = true): QuickPromptAgent => ({
	agentId: name,
	sessionId: `session-${name}`,
	draft: { agentId: name, backendProfileId: "local", interactionSessionId: `native:${name}` },
	read: `read-${name}`,
	files,
});

const read = (
	rows: WorkListedRow[],
	boxes: Record<string, WorkRowBox> = {},
	prompts: Record<string, QuickPromptAgent> = {},
) =>
	quickTargets(rows, {
		boxOf: (each) => boxes[each.name] ?? (each.written ? "conversation" : "writeFirst"),
		promptOf: (each) => prompts[each.name],
		filesOn: (profile) => profile === "local",
		withDetail: (name, detail) => `${name} · ${detail}`,
	});

describe("quickTargets", () => {
	it("writes as Work's box does, at the place Work keeps the draft", () => {
		const place = { organization: "org-1", conversation: "cnv-1" };
		const [lead, ray, pi] = read(
			[row("lead", { written: true, place, waits: true, provider: "claude" }), row("ray"), row("pi")],
			{ pi: "agentWork" },
		);
		expect(lead).toEqual({
			recipient: { id: "local\nlead", name: "lead", provider: "claude", waits: true, kind: "message", files: true },
			profile: "local",
			agentId: "lead",
			conversation: place,
			place: draftPlace(conversationKey("org-1", "cnv-1")),
		});
		expect(ray).toMatchObject({ recipient: { kind: "first", files: false }, place: writeFirstPlace("local", "ray") });
		expect(pi?.recipient.kind).toBe("opensInDure");
		expect(pi?.place).toBeUndefined();
	});

	it("writes to an agent's own work through its composer where Work shows one, and opens it in Work otherwise", () => {
		const rows = [row("codex"), row("pi"), row("lead", { written: true, place: { organization: "o", conversation: "c" } })];
		const boxes: Record<string, WorkRowBox> = { codex: "agentWork", pi: "agentWork" };
		const [codex, pi, lead] = read(rows, boxes, { codex: prompt("codex"), lead: prompt("lead") });
		expect(codex).toEqual({
			recipient: { id: "local\ncodex", name: "codex", waits: false, kind: "prompt", files: true },
			profile: "local",
			agentId: "codex",
			prompt: prompt("codex"),
		});
		// The terminal alone, an ended or a signed-out session: no composer.
		expect(pi?.recipient).toMatchObject({ kind: "opensInDure", files: false });
		expect(pi?.prompt).toBeUndefined();
		// A conversation with the person is written into as Work's box does.
		expect(lead?.recipient.kind).toBe("message");
		expect(lead?.prompt).toBeUndefined();
		// Files go with a prompt only where the agent's session takes them.
		const [bare] = read([row("codex")], boxes, { codex: prompt("codex", false) });
		expect(bare?.recipient).toMatchObject({ kind: "prompt", files: false });
	});

	it("opens in Work a conversation whose workspace is not reached yet", () => {
		const [lead] = read([row("lead", { written: true })]);
		expect(lead?.recipient.kind).toBe("opensInDure");
		expect(lead?.place).toBeUndefined();
	});

	it("tells two of one name apart by their computer, as the menu does", () => {
		const targets = read([
			row("lead", { key: "local\nlead" }),
			row("lead", { key: "build\nlead", profile: "build", computer: "Build box" }),
			row("ray"),
		]);
		expect(targets.map((each) => each.recipient.detail)).toEqual(["This computer", "Build box", undefined]);
	});
});

describe("chosenTarget", () => {
	const targets = read([row("lead"), row("pi"), row("codex")], { pi: "agentWork", codex: "agentWork" }, { codex: prompt("codex") });

	it("is the one last picked while it can be written to here, else none", () => {
		expect(chosenTarget(targets, "local\nlead")?.recipient.name).toBe("lead");
		expect(chosenTarget(targets, "local\ncodex")?.recipient.name).toBe("codex");
		expect(chosenTarget(targets, "local\npi")).toBeUndefined();
		expect(chosenTarget(targets, "local\ngone")).toBeUndefined();
		expect(chosenTarget(targets, undefined)).toBeUndefined();
	});
});

describe("quickDraft", () => {
	const file: TeamDraftFile = { fileName: "a.txt", mediaType: "text/plain", bytes: 4, dataB64: "dGVzdA==" };

	it("shows the files by id without their bytes, and the quote only of a reply", () => {
		const quote = quickQuote({ is: "words", seq: 2, author: "prn-1", words: "Shall I?" }, () => "Lead");
		const draft = { body: "Yes", chosen: [], files: [file], sending: false };
		expect(quickDraft({ ...draft, answers: { seq: 2 } }, { fileId: () => "file-1", quote })).toEqual({
			body: "Yes",
			files: [{ id: "file-1", fileName: "a.txt", mediaType: "text/plain", bytes: 4 }],
			sending: false,
			quote: { is: "words", name: "Lead", words: "Shall I?" },
		});
		expect(quickDraft(draft, { fileId: () => "file-1", quote }).quote).toBeUndefined();
	});

	it("says the draft's own notice before the box's", () => {
		const draft = { body: "", chosen: [], files: [], sending: false };
		expect(quickDraft(draft, { fileId: () => "", notice: { reason: "not_sent" } }).notice).toEqual({
			reason: "not_sent",
		});
		expect(
			quickDraft({ ...draft, notice: { reason: "denied" } }, { fileId: () => "", notice: { reason: "not_sent" } }).notice,
		).toEqual({ reason: "denied" });
	});
});
