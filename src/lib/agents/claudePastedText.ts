/** Text the person pasted into Claude Code's prompt, which Claude Code
 * records inside its own envelope. Claude Code 2.1.332 writes
 * `<pasted_content id="49de">`, a newline, the text, a newline and
 * `</pasted_content id="49de">`, with an id of exactly four lowercase
 * hexadecimal characters; before an envelope that starts the message it
 * writes a blank line pair, and after one that ends it a newline. A prompt
 * Dure writes to a native agent arrives as such a paste. The transcript
 * reader takes the envelope off its messages (`dure-provider-transcript`,
 * `claude_pasted_content`); a prompt that reaches the app another way (a
 * hook, a file's recent prompts) comes through here. The shared table
 * `crates/dure-app/provider-transcript/testdata/claude-pasted-content-v1.json`
 * holds the rule. */
const PASTED_BLOCK =
	/(^\n\n)?<pasted_content id="([0-9a-f]{4})">\n([\s\S]*?)\n<\/pasted_content id="\2">(\n$)?/gu;

/** `text` with every envelope of Claude Code's exact shape taken off and its
 * text left in place. Anything else stays as written. */
export function claudePastedText(text: string): string {
	return text.replace(PASTED_BLOCK, (_block, _before, _id, body) => body);
}

/** An opening tag that starts a prompt, with the blank lines before it. */
const LEADING_OPEN = /^(\n\n)?<pasted_content id="([0-9a-f]{4})">\n/u;

/** `claudePastedText` for a prompt that may have been cut short: the recent
 * prompts a conversation file keeps are cut to 4096 characters, which can
 * leave the opening tag of a long paste without its close. That tag goes
 * too, so a summary starts with the person's words. */
export function claudeCutPastedText(text: string): string {
	const whole = claudePastedText(text);
	const open = LEADING_OPEN.exec(whole);
	if (!open || whole.includes(`</pasted_content id="${open[2]}">`))
		return whole;
	return whole.slice(open[0].length);
}
