// The text files Atlas sends in its conversation with the person (#3114): a
// long Markdown note with raw HTML that must show as text, a code file, and a
// log longer than the 64 KB a preview reads, both with lines wider than a
// card.
import type { TeamAttachment } from "@/lib/team/teamModel";

const NOTES = `# Rules for message text

Messages and the Markdown files they carry read alike: **one parser**, _no HTML_, as [the policy](https://example.com/policy) says.

## What renders

- **bold**, _emphasis_ and \`code\`
- [links to the web](https://example.com/policy), opened outside the app
- lists, quotes and fenced code

> A quote stays a quote.

## What never renders

Raw HTML shows as the text it is: <b>not bold</b>, and
<script>alert("hello")</script> is only words on the page.

## Fixtures

1. Keep every fixture under 64 KB unless it tests the cut.
2. Name files by what they hold, not by the test.
3. Write the copy in English first; the other languages follow.

\`\`\`md
**bold**, _emphasis_, \`code\`, [links](https://example.com)
\`\`\`

## Open questions

- Should a quote inside a list keep its bar?
- Do headings in a preview need their own size?
- Who reviews a fixture's copy?
`;

const CODE = `import { parseMessageContent, type MessageBlock, type MessageContentOptions } from "@/lib/team/messageContent";

/** A message body as the one parser reads it: never HTML, links only to
 * the web or a mail address. */
export function renderMessage(body: string): string[] {
	const tree = parseMessageContent(body);
	const lines: string[] = [];
	for (const block of tree.blocks) {
		switch (block.kind) {
			case "paragraph":
				lines.push(block.text);
				break;
			case "code":
				lines.push(...block.lines.map((line) => \`    \${line}\`));
				break;
			case "quote":
				lines.push(\`> \${block.text}\`);
				break;
		}
	}
	return lines;
}
`;

const LOG = Array.from(
	{ length: 1800 },
	(_, index) =>
		`2026-12-21T09:${String(Math.floor(index / 60) % 60).padStart(2, "0")}:${String(index % 60).padStart(2, "0")}Z build step ${index + 1}: compiled src/module-${index % 97}.ts in ${(index * 7) % 113} ms${index % 3 === 1 ? ` (warning: src/components/team/module-${index % 97}.tsx:42:7 'lines' is declared but its value is never read)` : ""}`,
).join("\n");

const TEXTS: ReadonlyMap<string, string> = new Map([
	["message-rules.md", NOTES],
	["renderMessage.ts", CODE],
	["build.log", LOG],
]);

/** The text of a fixture file, by its name. */
export function fixtureText(name: string): string | undefined {
	return TEXTS.get(name);
}

/** A fixture text file, as the host stores it: `text/plain`, its size its
 * UTF-8 bytes. */
export function fixtureTextAttachment(id: string, name: string): TeamAttachment {
	const text = TEXTS.get(name) ?? "";
	return { id, name, mediaType: "text/plain", bytes: new TextEncoder().encode(text).length, sha256: "0".repeat(64) };
}
