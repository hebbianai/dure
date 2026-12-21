// Pure model for the Work conversation's Files tab (#2651): files sent by the
// agent newest first, plus links to pull requests and issues in its messages.
import type {
	TeamAttachment,
	TeamMessage,
	TeamPrincipal,
} from "@/lib/team/teamModel";

export interface WorkSideFileItem {
	readonly key: string;
	readonly attachment: TeamAttachment;
	readonly seq: number;
	readonly createdAtMs: number;
}

export interface WorkSideLinkItem {
	readonly key: string;
	readonly kind: "pr" | "issue";
	readonly owner: string;
	readonly repo: string;
	readonly number: number;
	readonly url: string;
	readonly seq: number;
	readonly createdAtMs: number;
}

export interface WorkSideFilesModel {
	readonly files: readonly WorkSideFileItem[];
	readonly links: readonly WorkSideLinkItem[];
}

const GITHUB_ITEM_URL_RE =
	/https?:\/\/github\.com\/([A-Za-z0-9_.-]+)\/([A-Za-z0-9_.-]+)\/(pull|issues)\/(\d+)(?:[/?#][^\s)\]>'"]*)?/g;

const MAX_TEXT_PREVIEW_BYTES = 512 * 1024;

const TEXT_EXTENSIONS = new Set([
	"md",
	"markdown",
	"txt",
	"json",
	"ts",
	"tsx",
	"js",
	"jsx",
	"mjs",
	"cjs",
	"py",
	"rs",
	"go",
	"sh",
	"bash",
	"zsh",
	"css",
	"html",
	"xml",
	"yaml",
	"yml",
	"toml",
	"sql",
	"diff",
	"patch",
	"log",
	"csv",
]);

function stripTrailingPunctuation(url: string): string {
	return url.replace(/[.,;:!?]+$/, "");
}

function isAgentMessage(
	message: TeamMessage,
	directory: ReadonlyMap<string, TeamPrincipal>,
	viewer?: string,
): boolean {
	if (message.deletedAtMs !== undefined) return false;
	const author = directory.get(message.author);
	if (author) return author.kind === "agent";
	return viewer !== undefined && message.author !== viewer;
}

/** Collects files attached by the agent and GitHub PR/issue links mentioned in
 * the agent's messages, both ordered newest first. */
export function extractWorkSideFiles(
	messages: readonly TeamMessage[],
	directory: ReadonlyMap<string, TeamPrincipal>,
	viewer?: string,
): WorkSideFilesModel {
	const agentMessages = messages
		.filter((message) => isAgentMessage(message, directory, viewer))
		.sort((left, right) => right.seq - left.seq);

	const files: WorkSideFileItem[] = [];
	const links: WorkSideLinkItem[] = [];
	const seenLinks = new Set<string>();

	for (const message of agentMessages) {
		if (message.attachments && message.attachments.length > 0) {
			for (const attachment of message.attachments) {
				files.push({
					key: `${message.seq}:${attachment.id}`,
					attachment,
					seq: message.seq,
					createdAtMs: message.createdAtMs,
				});
			}
		}

		if (message.body) {
			GITHUB_ITEM_URL_RE.lastIndex = 0;
			let match = GITHUB_ITEM_URL_RE.exec(message.body);
			while (match !== null) {
				const owner = match[1];
				const repo = match[2];
				const kind = match[3] === "pull" ? "pr" : "issue";
				const number = Number.parseInt(match[4], 10);
				if (owner && repo && Number.isInteger(number) && number > 0) {
					const dedupeKey = `${owner.toLowerCase()}/${repo.toLowerCase()}#${kind}:${number}`;
					if (!seenLinks.has(dedupeKey)) {
						seenLinks.add(dedupeKey);
						links.push({
							key: dedupeKey,
							kind,
							owner,
							repo,
							number,
							url: stripTrailingPunctuation(match[0]),
							seq: message.seq,
							createdAtMs: message.createdAtMs,
						});
					}
				}
				match = GITHUB_ITEM_URL_RE.exec(message.body);
			}
		}
	}

	return { files, links };
}

/** Whether a non-image attachment is safe and small enough to preview as plain
 * text inside the Work right side. */
export function canPreviewTextAttachment(
	attachment: Pick<TeamAttachment, "name" | "mediaType" | "bytes">,
): boolean {
	if (attachment.bytes > MAX_TEXT_PREVIEW_BYTES) return false;
	const mime = attachment.mediaType.toLowerCase();
	if (
		mime.startsWith("text/") ||
		mime === "application/json" ||
		mime === "application/xml" ||
		mime === "application/javascript" ||
		mime === "application/typescript"
	) {
		return true;
	}
	const dot = attachment.name.lastIndexOf(".");
	if (dot <= 0) return false;
	return TEXT_EXTENSIONS.has(attachment.name.slice(dot + 1).toLowerCase());
}

/** Decodes a base64 attachment payload into UTF-8 text. Returns `null` if the
 * base64 string is malformed. */
export function decodeBase64Utf8(dataB64: string): string | null {
	try {
		const binary = atob(dataB64);
		const bytes = new Uint8Array(binary.length);
		for (let i = 0; i < binary.length; i += 1) {
			bytes[i] = binary.charCodeAt(i);
		}
		return new TextDecoder("utf-8", { fatal: false }).decode(bytes);
	} catch {
		return null;
	}
}
