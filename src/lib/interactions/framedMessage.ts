// What another machine wrote, in a message a link framed for an agent
// (#1799), and how its sender is named, in words of no app's own: the
// desktop and the phone word the rest themselves.

/** How Markdown opens a heading, a quote or a list item. */
const LINE_MARKER = /^(?:#{1,6}|>|[-*+]|\d+[.)])\s+/u;

/** The first line of `text` that says something, without its Markdown, and
 * the text after it. */
export function opening(text: string): { line: string; rest: string } {
	const lines = text.split("\n");
	for (const [index, line] of lines.entries()) {
		const words = line
			.trim()
			.replace(LINE_MARKER, "")
			.replace(/\*\*|`/gu, "");
		if (/[\p{L}\p{N}]/u.test(words)) {
			return {
				line: words,
				rest: lines
					.slice(index + 1)
					.join("\n")
					.trim(),
			};
		}
	}
	return { line: "", rest: text };
}

/** IDs up to this long show whole; a longer one shows its start. */
const WHOLE_ID = 16;
const SHORT_ID = 12;

/** An agent ID short enough to read, when the agent has no name. */
export function shortRemoteAgentId(agentId: string): string {
	return agentId.length <= WHOLE_ID
		? agentId
		: `${agentId.slice(0, SHORT_ID)}…`;
}

/** An agent on another backend: its Run name there, else a short form of its
 * ID. */
export function remoteAgentName(remote: {
	readonly agentId: string;
	readonly name?: string;
}): string {
	return remote.name ?? shortRemoteAgentId(remote.agentId);
}

/** What an agent on another backend wrote, from the message this computer's
 * backend framed for its agent: the last quote in it, unquoted, and whether
 * the message ends with it, as a message or a relay does; a child Run's
 * result quotes its answer and then says how to read the rest. The frame's
 * own words, which name the sender by ID, are for the agent. Undefined when
 * nothing is quoted. */
export function remoteQuote(
	framed: string,
): { readonly text: string; readonly ends: boolean } | undefined {
	const lines = framed.replace(/\n+$/u, "").split("\n");
	let end = lines.length;
	while (end > 0 && !lines[end - 1].startsWith(">")) end -= 1;
	if (end === 0) return undefined;
	let start = end;
	while (start > 0 && lines[start - 1].startsWith(">")) start -= 1;
	return {
		text: lines
			.slice(start, end)
			.map((line) => line.replace(/^> ?/u, ""))
			.join("\n")
			.trim(),
		ends: end === lines.length,
	};
}

/** What another machine wrote, in a message a link framed for an agent: its
 * first line, and the rest; nothing when the message quotes nothing. Never
 * the frame, which names the sender by ID. */
export function framedMessagePreview(markdown: string): {
	title: string;
	text: string;
} {
	const quote = remoteQuote(markdown);
	if (!quote) return { title: "", text: "" };
	const { line, rest } = opening(quote.text);
	return { title: line, text: rest };
}
