/** Text the person pasted into Claude Code's prompt, which Claude Code
 * records inside its own envelope: `<pasted_content id="49de">`, the text,
 * then the closing tag of the same id, each tag on its own line, with blank
 * lines around it. A prompt Dure writes to a native agent arrives as such a
 * paste. The transcript reader takes the envelope off its messages
 * (`dure-provider-transcript`, `claude_pasted_content`); a prompt that
 * reaches the app by another way (a hook, a file's recent prompts) comes
 * through here. A tag without its closing tag stays as written. */
const PASTED_BLOCK =
	/<pasted_content id="([A-Za-z0-9]+)">\n?([\s\S]*?)\n?<\/pasted_content id="\1">/gu;

export function claudePastedText(text: string): string {
	const unwrapped = text.replace(PASTED_BLOCK, (_block, _id, body) => body);
	return unwrapped === text ? text : unwrapped.trim();
}
