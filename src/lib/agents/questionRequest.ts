/** A native agent's pending question as the Host projects it, shared by the
 * desktop and phone chats. The Host names the question (`attentionId`) and
 * carries what its provider asked while the terminal shows that question's
 * own dialog. The chats show it, and answer it by picking one of its options
 * while the Host says that dialog takes one (`answerableQuestion`); else they
 * lead to the terminal, where it is answered.
 * This module imports nothing, so the phone's build can share it. */

interface AgentQuestionOption {
	readonly label: string;
	/** The label as the Host holds it, which an answer names, where the one
	 * shown leaves formatting characters out. */
	readonly exactLabel?: string;
	readonly description?: string;
}

export interface AgentQuestion {
	/** A short label for the question, such as `Database`. */
	readonly header?: string;
	readonly question: string;
	/** As an option's `exactLabel`. */
	readonly exactQuestion?: string;
	readonly options: readonly AgentQuestionOption[];
	/** The person may pick more than one option. */
	readonly multiSelect?: true;
	/** The person may answer in their own words instead. */
	readonly otherAnswer?: true;
}

/** The questions a provider asks at once, in its order. */
export interface AgentQuestionRequest {
	readonly questions: readonly AgentQuestion[];
	/** The dialog that asks them, while the Host would type an option's key
	 * into it: an option is picked from here only then. */
	readonly dialogName?: string;
	/** The Host takes the person's answers to all of the questions and hands
	 * them to the agent: they are sent whole then, and never as a key. */
	readonly takesAnswers?: true;
}

// The Host's bounds (hmux-session-protocol `agent_question.rs`).
const MAX_QUESTIONS = 4;
const MAX_OPTIONS = 8;
const MAX_TEXT_BYTES = 1024;
const MAX_TOTAL_BYTES = 8192;
const MAX_DIALOG_NAME_BYTES = 2048;
// Rendering removes formatting characters again so no Host version can
// reorder what the person reads.
const FORMATTING = /\p{Cf}/gu;

const record = (value: unknown): value is Record<string, unknown> =>
	typeof value === "object" && value !== null && !Array.isArray(value);
const bytes = (value: string) => new TextEncoder().encode(value).length;

/** A control character, other than the line breaks `lines` allows. */
function hasControl(value: string, lines: boolean): boolean {
	return [...value].some((character) => {
		if (lines && character === "\n") return false;
		const code = character.codePointAt(0) ?? 0;
		return code < 0x20 || (code >= 0x7f && code < 0xa0);
	});
}

/** A bounded text with something to read once its formatting characters are
 * gone, on one line or, where `lines` allows, on several; else undefined. */
function text(value: unknown, lines: boolean): string | undefined {
	if (typeof value !== "string" || bytes(value) > MAX_TEXT_BYTES) {
		return undefined;
	}
	const shown = value.replace(FORMATTING, "");
	return !hasControl(value, lines) && shown.trim() ? shown : undefined;
}

/** An optional text: absent when empty, undefined when malformed. */
function optionalText(
	value: unknown,
	lines: boolean,
): { readonly text?: string } | undefined {
	if (value === undefined || value === "") return {};
	const shown = text(value, lines);
	return shown === undefined ? undefined : { text: shown };
}

/** `text` as it came, when an answer has to name it so and it is not the one
 * shown. */
const exactly = (raw: unknown, shown: string, answered: boolean) =>
	answered && raw !== shown ? (raw as string) : undefined;

function parseOption(
	value: unknown,
	answered: boolean,
): AgentQuestionOption | undefined {
	if (!record(value)) return undefined;
	const label = text(value.label, false);
	const description = optionalText(value.description, true);
	if (label === undefined || description === undefined) return undefined;
	const exactLabel = exactly(value.label, label, answered);
	return {
		label,
		...(exactLabel ? { exactLabel } : {}),
		...(description.text ? { description: description.text } : {}),
	};
}

function parseQuestion(
	value: unknown,
	answered: boolean,
): AgentQuestion | undefined {
	if (!record(value) || !Array.isArray(value.options)) return undefined;
	const question = text(value.question, true);
	const header = optionalText(value.header, false);
	const options = value.options.map((option) => parseOption(option, answered));
	const otherAnswer = value.otherAnswer === true;
	if (
		question === undefined ||
		header === undefined ||
		options.length > MAX_OPTIONS ||
		(options.length === 0 && !otherAnswer) ||
		options.some((option) => option === undefined) ||
		new Set(options.map((option) => option?.label)).size !== options.length
	) {
		return undefined;
	}
	const exactQuestion = exactly(value.question, question, answered);
	return {
		...(header.text ? { header: header.text } : {}),
		question,
		...(exactQuestion ? { exactQuestion } : {}),
		options: options as AgentQuestionOption[],
		...(value.multiSelect === true ? { multiSelect: true as const } : {}),
		...(otherAnswer ? { otherAnswer: true as const } : {}),
	};
}

/** What a pending question asks, from its `questions`. Optional presentation
 * from newer Hosts must never invalidate the Host's semantic state: anything
 * malformed is simply absent, and the question is answered in the terminal as
 * before. */
export function parseAgentQuestionRequest(
	value: unknown,
): AgentQuestionRequest | undefined {
	if (
		!record(value) ||
		!Array.isArray(value.questions) ||
		value.questions.length === 0 ||
		value.questions.length > MAX_QUESTIONS
	) {
		return undefined;
	}
	const takesAnswers = value.takesAnswers === true;
	const questions = value.questions.map((question) =>
		parseQuestion(question, takesAnswers),
	);
	if (questions.some((question) => question === undefined)) return undefined;
	const asked = questions as AgentQuestion[];
	const total = asked
		.flatMap((question) => [
			question.header ?? "",
			question.question,
			...question.options.flatMap((option) => [
				option.label,
				option.description ?? "",
			]),
		])
		.reduce((sum, shown) => sum + bytes(shown), 0);
	const distinct = new Set(asked.map((question) => question.question));
	if (total > MAX_TOTAL_BYTES || distinct.size !== asked.length) {
		return undefined;
	}
	return {
		questions: asked,
		...(isDialogName(value.dialogName) ? { dialogName: value.dialogName } : {}),
		...(takesAnswers ? { takesAnswers: true as const } : {}),
	};
}

/** A name a program can give its dialog, as the Host bounds it: one line with
 * something to read and nothing hidden, longer than any one text it asks. */
function isDialogName(value: unknown): value is string {
	return (
		typeof value === "string" &&
		bytes(value) <= MAX_DIALOG_NAME_BYTES &&
		value.trim() !== "" &&
		!hasControl(value, false) &&
		value.replace(FORMATTING, "") === value
	);
}

/** The question a chat may answer now by picking one of its options: while
 * the Host says the request's dialog takes an answer (`dialogName`), its one
 * question, when each of that question's options answers it alone. A
 * question that takes several options, beside another question or in the
 * person's own words is answered in the terminal. */
export function answerableQuestion(
	request: AgentQuestionRequest,
): AgentQuestion | undefined {
	const [question, ...more] = request.questions;
	return request.dialogName &&
		question &&
		more.length === 0 &&
		!question.multiSelect &&
		question.options.length > 0
		? question
		: undefined;
}

/** A question a chat can show. */
export interface PendingQuestion {
	readonly attentionId: string;
	readonly request: AgentQuestionRequest;
}

/** The question the agent waits on now, while the Host shows what it asks.
 * A question without it (an older Host, a dialog the Host cannot tell is the
 * question's, or one a card cannot say whole) stays the terminal's to show. */
export function pendingQuestion(
	runtime:
		| {
				readonly lifecycle: string;
				readonly attention: string;
				readonly attentionId?: string;
				readonly questionRequest?: AgentQuestionRequest;
		  }
		| undefined,
): PendingQuestion | undefined {
	if (
		runtime?.lifecycle !== "running" ||
		runtime.attention !== "input_required" ||
		!runtime.attentionId ||
		!runtime.questionRequest
	) {
		return undefined;
	}
	return { attentionId: runtime.attentionId, request: runtime.questionRequest };
}
