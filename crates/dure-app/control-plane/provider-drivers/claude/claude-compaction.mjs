/**
 * Claude Code's summary of a compacted conversation, as Chat reads it: from
 * the history a Chat starts from (`agent-sdk-history.mjs`) and from the live
 * stream (`agent-sdk-query.mjs`). The shared transcript reader
 * (`dure-provider-transcript`, `conversation_summary`) reads it the same way,
 * and both are held to one table:
 * `crates/dure-app/provider-transcript/testdata/claude-compaction-summary-v1.json`.
 *
 * A timeline keeps it as provider evidence of its own kind
 * (`dure_app::AgentConversationSummaryV1`), which every reader takes and an
 * older one leaves out.
 */

/** dure_app::AGENT_CONVERSATION_SUMMARY_EVIDENCE_KIND_V1 */
export const CONVERSATION_SUMMARY_EVIDENCE_KIND = "conversation_summary";

/** The command the person has Claude Code compact a conversation with. */
const COMPACT_COMMAND = "/compact";

/** Claude Code frames its summary with notes for its model, each marked by a
 * tag, and each a note only in the one place Claude Code writes it: a summary
 * can quote the same tags. This one opens the text, its sentence below it. */
const OPENING_NOTE = "<artifact-content-authored-by-others/>";
/** One of these opens the second paragraph, right above the summary. */
const TOOLS_NOTES = [
	["<system-reminder>", "</system-reminder>"],
	["<tools-used-before-summary>", "</tools-used-before-summary>"],
];
/** This one is a paragraph after the summary, its sentence below it. */
const CLOSING_NOTE = "<remote-control-device-report/>";

/** How many of `lines` the paragraph that starts them takes. */
function paragraphLines(lines) {
	const blank = lines.findIndex((line) => line.trim() === "");
	return blank === -1 ? lines.length : blank;
}

/** How many lines the tools note that opens `paragraph` takes: none when it
 * opens with anything else, or with a tag its paragraph never closes. */
function toolsNoteLines(paragraph) {
	const lines = paragraph.slice(0, paragraphLines(paragraph));
	const note = TOOLS_NOTES.find(([open]) => lines[0]?.startsWith(open));
	if (!note) return 0;
	const last = lines.findIndex((line) => line.trimEnd().endsWith(note[1]));
	return last === -1 ? 0 : last + 1;
}

/** The summary Claude Code recorded, without its notes to its model. */
export function claudeSummaryText(recorded) {
	const lines = recorded.split("\n");
	if (lines[0].trim() === OPENING_NOTE) lines.splice(0, 2);
	const second = Math.min(paragraphLines(lines) + 1, lines.length);
	lines.splice(second, toolsNoteLines(lines.slice(second)));
	const closing = lines.findLastIndex((line) => line.trim() === CLOSING_NOTE);
	if (
		closing > 0 &&
		lines[closing - 1].trim() === "" &&
		paragraphLines(lines.slice(closing)) === 2
	) {
		lines.splice(closing, 2);
	}
	return lines.join("\n").trim();
}

/** What had Claude Code compact the conversation, as its record names it. */
export function compactionTrigger(value) {
	return value === "manual" || value === "auto" ? value : undefined;
}

/** `typed` when it is the command that has Claude Code compact a
 * conversation, perhaps with what to keep. */
export function compactCommand(typed) {
	return typeof typed === "string" && typed.trim().split(/\s/u, 1)[0] === COMPACT_COMMAND
		? typed.trim()
		: undefined;
}

/** A summary in the shape a timeline keeps it: only what is known. */
export function conversationSummary({ markdown, trigger, command }) {
	return Object.freeze({
		markdown,
		...(trigger ? { trigger } : {}),
		...(command ? { command } : {}),
	});
}

/** The timeline body of `summary`, provider evidence under `namespace`. */
export function conversationSummaryEvidence(namespace, summary) {
	return {
		kind: CONVERSATION_SUMMARY_EVIDENCE_KIND,
		namespace,
		type: "provider_evidence",
		value: summary,
	};
}

const encoder = new TextEncoder();
const decoder = new TextDecoder();

/** The first `bytes` UTF-8 bytes of `text`, never splitting a character. */
function beginning(text, bytes) {
	const encoded = encoder.encode(text);
	if (encoded.length <= bytes) return text;
	let end = bytes;
	while (end > 0 && (encoded[end] & 0xc0) === 0x80) end -= 1;
	return decoder.decode(encoded.subarray(0, end));
}

/** Ever shorter beginnings of `text`, marked as clipped: half as long each
 * time, down to a kilobyte. */
function* clipped(text) {
	for (
		let bytes = Math.floor(encoder.encode(text).length / 2);
		bytes >= 1024;
		bytes = Math.floor(bytes / 2)
	) {
		yield `${beginning(text, bytes)}…`;
	}
}

/** `summary`, or the largest form `fits` accepts: its Markdown's beginning,
 * then none of it, then the beginning of what the person told the command,
 * and at last the bare command. */
export function fittedSummary(summary, fits) {
	if (fits(summary)) return summary;
	const forms = [
		...[...clipped(summary.markdown), ""].map((markdown) => ({ ...summary, markdown })),
		...(summary.command === undefined
			? []
			: [...clipped(summary.command), "/compact"].map((command) => ({
					...summary,
					command,
					markdown: "",
				}))),
	].map(conversationSummary);
	return forms.find(fits) ?? conversationSummary({ ...summary, command: undefined, markdown: "" });
}
