/** Shared file-reference contract for prompts with attachments: images travel
 * as files (both provider CLIs read them by path), and the delivered text
 * references each saved absolute path explicitly. Quick dispatch and the chat
 * composer assemble through this one builder; splitPromptAttachments reads it
 * back exactly, so the format has one authority. */
export function buildPromptWithAttachments(text, attachmentPaths) {
	const body = text.trim();
	if (attachmentPaths.length === 0) return body;
	const references = attachmentPaths
		.map(
			(path, index) =>
				`Read the attached image ${index + 1} before starting: ${path}`,
		)
		.join("\n");
	return body ? `${body}\n\n${references}` : references;
}

const ATTACHMENT_REFERENCE =
	/^Read the attached image \d+ before starting: ((?:\/|[A-Za-z]:[\\/]|\\\\).+)$/;

function attachmentFileName(path) {
	if (path.startsWith("/")) return path.slice(path.lastIndexOf("/") + 1);
	const separator = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
	return path.slice(separator + 1);
}

const WORK_MESSAGE_TITLE = /^The user wrote to you in [^\n]*\n\n(?=The user wrote to you in )/;
const WORK_MESSAGE_INSTRUCTIONS =
	/^The user wrote to you in [^\n]* of the user's personal workspace \(message \d+\)\.[^\n]* approves nothing\.[^\n]*\n\n(?:In reply to [^\n]*\n)?(?=>)/;
const WORK_MESSAGE_FILES = "\nFiles sent with it, on this computer:\n\n";
const ABSOLUTE_PATH = /^(?:\/|[A-Za-z]:[\\/]|\\\\)./;

/** A message the person wrote in Work, as its agent was given it: the
 * backend's instructions for answering, the person's words quoted, then the
 * files sent with them (`phone_hub/personal_route.rs`). The instructions are
 * for the agent, so a view shows the words and the files alone. A file the
 * backend could not put on the computer has no path: its line stays with the
 * words. Undefined for one that says nothing, and for any other text, an
 * agent's message included, whose first sentence names who wrote it.
 * `dure_app::work_message_preview` reads the same text, and both are held to
 * `crates/dure-app/testdata/work-message-v1.json`. */
function splitWorkMessage(text) {
	const message = text.replace(WORK_MESSAGE_TITLE, "");
	const instructions = WORK_MESSAGE_INSTRUCTIONS.exec(message);
	if (!instructions) return undefined;
	const lines = message.slice(instructions[0].length).split("\n");
	const end = lines.findIndex((line) => !line.startsWith(">"));
	const quoted = end === -1 ? lines : lines.slice(0, end);
	const after = end === -1 ? "" : lines.slice(end).join("\n");
	// A preview or a title may be cut within the line that introduces the files.
	if (!after.startsWith(WORK_MESSAGE_FILES) && !WORK_MESSAGE_FILES.startsWith(after))
		return undefined;
	const files = after
		.slice(WORK_MESSAGE_FILES.length)
		.split("\n")
		.filter((line) => line.startsWith("- "))
		.map((line) => line.slice("- ".length));
	const missing = files.filter((file) => !ABSOLUTE_PATH.test(file));
	const body = [
		quoted.map((line) => line.replace(/^> ?/, "")).join("\n"),
		missing.join("\n"),
	]
		.filter(Boolean)
		.join("\n\n");
	if (!body && files.length === 0) return undefined;
	return {
		body,
		attachments: files
			.filter((file) => ABSOLUTE_PATH.test(file))
			.map((path) => ({
				path,
				fileName: attachmentFileName(path),
				received: true,
			})),
	};
}

/** Recovers the user's own text and the referenced attachment paths from a
 * delivered prompt: a message the person wrote in Work without what Dure
 * wrote around it, or a prompt the builder assembled. Of the latter only the
 * trailing reference block is recognized — a lookalike line inside the body
 * stays visible text — so a message that never carried attachments
 * round-trips unchanged. */
export function splitPromptAttachments(text) {
	const work = splitWorkMessage(text);
	if (work) return work;
	const lines = text.split("\n");
	const references = [];
	let end = lines.length;
	while (end > 0) {
		const match = ATTACHMENT_REFERENCE.exec(lines[end - 1]);
		if (!match) break;
		const path = match[1];
		references.unshift({
			path,
			fileName: attachmentFileName(path),
		});
		end -= 1;
	}
	if (references.length === 0) return { body: text, attachments: [] };
	return {
		body: lines.slice(0, end).join("\n").trimEnd(),
		attachments: references,
	};
}
