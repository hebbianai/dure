/** A native agent's pending approval as the Host projects it, shared by the
 * desktop and phone chats. The Host names the approval (`attentionId`) and
 * carries what its provider asked; the chats show it and answer it through
 * the Host, which writes the provider's keys only while this exact approval
 * is pending, its dialog is on the terminal, and no one has typed there since
 * it was raised.
 * This module imports nothing, so the phone's build can share it. */

/** One answer a provider offers for an approval. */
export type AgentApprovalChoice = "approve" | "approve_always" | "deny";

/** A pending approval's tool, bounded input summary and the answers that can
 * be given from here. None while the request's dialog is not on the terminal:
 * the surface then shows the request and leads to the terminal. */
export interface AgentApprovalRequest {
	readonly toolName: string;
	readonly summary?: string;
	readonly choices: readonly AgentApprovalChoice[];
	/** The tool name and the summary say the whole request, as the provider
	 * gave it: its reporter says so, and this reading took nothing out. Neither
	 * can be seen in the text itself. */
	readonly whole?: true;
	/** The dialog the choices answer, present exactly when there are any. */
	readonly dialogName?: string;
	/** What "Always allow" saves, as the dialog shows it: the rule as the
	 * provider writes it, such as `Bash(npm run *)`. Only beside `dialogName`;
	 * `approve_always` is offered with it alone, never in `choices`, so
	 * surfaces that predate it do not offer that choice without the rule. */
	readonly alwaysRule?: string;
}

const CHOICES: ReadonlySet<string> = new Set<AgentApprovalChoice>([
	"approve",
	"approve_always",
	"deny",
]);
const TOOL_NAME_MAX_BYTES = 128;
const SUMMARY_MAX_BYTES = 2048;
const DIALOG_NAME_MAX_BYTES = 2048;
// The Host bounds what it carries; rendering removes formatting characters
// again so no Host version can reorder what the person approves.
const FORMATTING = /\p{Cf}/gu;

const record = (value: unknown): value is Record<string, unknown> =>
	typeof value === "object" && value !== null && !Array.isArray(value);
const bytes = (value: string) => new TextEncoder().encode(value).length;

/** A control character, other than the line breaks and tabs a multi-line
 * command keeps when `lineBreaks` allows them. */
function hasControl(value: string, lineBreaks: boolean): boolean {
	return [...value].some((character) => {
		if (lineBreaks && (character === "\n" || character === "\t")) return false;
		const code = character.codePointAt(0) ?? 0;
		return code < 0x20 || (code >= 0x7f && code < 0xa0);
	});
}

/** The answers a provider may offer: distinct, with a way to approve and a way
 * to refuse, or none at all. */
function isChoices(value: unknown): value is AgentApprovalChoice[] {
	return (
		Array.isArray(value) &&
		value.every((choice) => CHOICES.has(choice)) &&
		new Set(value).size === value.length &&
		(value.length === 0 ||
			(value.includes("approve") && value.includes("deny")))
	);
}

/** What a pending approval asks, from its `toolName`, `summary`, `choices`,
 * `dialogName`, `whole` and `alwaysRule`. Optional presentation from newer Hosts must never
 * invalidate the Host's semantic state: anything malformed is simply absent,
 * and the approval is answered in the terminal as before. A request whose Host
 * does not name the dialog on the terminal, as older ones cannot, has no
 * answer to give from here. */
export function parseAgentApprovalRequest(
	value: unknown,
): AgentApprovalRequest | undefined {
	if (!record(value)) return undefined;
	const { toolName, summary, choices, dialogName, whole, alwaysRule } = value;
	if (
		typeof toolName !== "string" ||
		!toolName ||
		bytes(toolName) > TOOL_NAME_MAX_BYTES ||
		hasControl(toolName, false) ||
		(summary !== undefined &&
			(typeof summary !== "string" ||
				bytes(summary) > SUMMARY_MAX_BYTES ||
				hasControl(summary, true))) ||
		!isChoices(choices)
	) {
		return undefined;
	}
	const asked = typeof summary === "string" ? summary : "";
	const shown = asked.replace(FORMATTING, "");
	const tool = toolName.replace(FORMATTING, "");
	const onTheTerminal =
		choices.length > 0 &&
		typeof dialogName === "string" &&
		dialogName !== "" &&
		bytes(dialogName) <= DIALOG_NAME_MAX_BYTES &&
		!hasControl(dialogName, false);
	// A rule shown otherwise than it is saved is not offered.
	const savesShown =
		onTheTerminal &&
		typeof alwaysRule === "string" &&
		alwaysRule.trim() !== "" &&
		bytes(alwaysRule) <= SUMMARY_MAX_BYTES &&
		!hasControl(alwaysRule, false) &&
		alwaysRule.replace(FORMATTING, "") === alwaysRule;
	return {
		toolName: tool,
		...(shown ? { summary: shown } : {}),
		...(onTheTerminal ? { choices, dialogName } : { choices: [] }),
		...(whole === true && tool === toolName && shown === asked
			? { whole: true as const }
			: {}),
		...(savesShown ? { alwaysRule } : {}),
	};
}

/** The tools that change a file. Their summary is the file's path, and the
 * change itself is not in it. */
const FILE_CHANGING_TOOLS: ReadonlySet<string> = new Set([
	"Edit",
	"MultiEdit",
	"NotebookEdit",
	"Write",
]);

/** What a card that takes answers does not show of its request: the change to
 * the file it names, or something else, such as what a fetched page is read
 * for. */
export type ApprovalUnshown = "file_change" | "other";

/** What the card of `request` leaves to the terminal, which every surface
 * says in one line so that a part is never shown as the whole request.
 * Nothing for a whole request, and for one answered in the terminal, whose
 * card leads there already. */
export function approvalUnshown(
	request: AgentApprovalRequest,
): ApprovalUnshown | undefined {
	if (request.whole || request.choices.length === 0) return undefined;
	return request.summary !== undefined &&
		FILE_CHANGING_TOOLS.has(request.toolName)
		? "file_change"
		: "other";
}

/** An approval a chat can show, and answer while it offers choices. */
export interface PendingApproval {
	readonly attentionId: string;
	readonly request: AgentApprovalRequest;
}

/** The approval the agent waits on now, when its provider said what it asks.
 * An approval without content (an older Host, or a prompt that is not a
 * plain approval) stays the terminal's to answer. */
export function pendingApproval(
	runtime:
		| {
				readonly lifecycle: string;
				readonly attention: string;
				readonly attentionId?: string;
				readonly approvalRequest?: AgentApprovalRequest;
		  }
		| undefined,
): PendingApproval | undefined {
	if (
		runtime?.lifecycle !== "running" ||
		runtime.attention !== "approval_required" ||
		!runtime.attentionId ||
		!runtime.approvalRequest
	) {
		return undefined;
	}
	return { attentionId: runtime.attentionId, request: runtime.approvalRequest };
}

/** Where one answer from this chat stands, for the approval it names. */
export interface ApprovalAnswerState {
	readonly attentionId: string;
	readonly state: "sending" | "sent" | "failed";
}

/** The card shows until this chat's answer reached the terminal; the Host
 * then moves on to the next state on its own. */
export function approvalShown(
	approval: PendingApproval | undefined,
	answer: ApprovalAnswerState | undefined,
): approval is PendingApproval {
	return (
		approval !== undefined &&
		!(answer?.attentionId === approval.attentionId && answer.state === "sent")
	);
}
