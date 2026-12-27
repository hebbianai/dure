import { isUnsafeDisplayCharacter } from "@/lib/ui/visibleText";
import type {
	HmuxAgentRuntimeState,
	HmuxProgramStatus,
} from "@/lib/ipc/hmuxContracts";

const STATES = new Set(["idle", "working", "blocked", "done", "error"]);
const BLOCKED_KINDS = new Set(["permission", "question", "auth"]);
const APP = /^[A-Za-z0-9_.+-]{1,32}$/;
const MESSAGE_MAX_BYTES = 2048;
const CONTROL = /\p{Cc}/u;
// The Host already removes bidirectional and invisible formatting characters;
// rendering removes them again so no Host version can reorder header text.
const FORMATTING = /\p{Cf}/gu;

const record = (value: unknown): value is Record<string, unknown> =>
	typeof value === "object" && value !== null && !Array.isArray(value);

/** Optional presentation from newer Hosts must never invalidate the Host's
 * semantic state: anything malformed is simply absent. */
export function parseProgramStatus(
	value: unknown,
): HmuxProgramStatus | undefined {
	if (!record(value) || !STATES.has(String(value.state))) return undefined;
	const state = value.state as HmuxProgramStatus["state"];
	const { blocked_kind, app, message } = value;
	if (
		(blocked_kind !== undefined &&
			(state !== "blocked" || !BLOCKED_KINDS.has(String(blocked_kind)))) ||
		(app !== undefined && (typeof app !== "string" || !APP.test(app))) ||
		(message !== undefined &&
			(typeof message !== "string" ||
				message.length === 0 ||
				new TextEncoder().encode(message).length > MESSAGE_MAX_BYTES ||
				CONTROL.test(message)))
	)
		return undefined;
	return {
		state,
		...(blocked_kind === undefined
			? {}
			: { blocked_kind: blocked_kind as HmuxProgramStatus["blocked_kind"] }),
		...(app === undefined ? {} : { app: app as string }),
		...(message === undefined ? {} : { message: message as string }),
	};
}

export type ProgramStatusNoticeKind =
	| "permission"
	| "question"
	| "auth"
	| "blocked"
	| "error";

export interface ProgramStatusNotice {
	kind: ProgramStatusNoticeKind;
	app?: string;
	message?: string;
}

/** Normal execution stays quiet: a program's own report earns a notice only
 * when it says it needs the user or has failed. */
export function programStatusNotice(
	status: HmuxProgramStatus | undefined,
): ProgramStatusNotice | undefined {
	if (status?.state !== "blocked" && status?.state !== "error") return undefined;
	const message = status.message?.replace(FORMATTING, "");
	return {
		kind:
			status.state === "error" ? "error" : (status.blocked_kind ?? "blocked"),
		...(status.app === undefined ? {} : { app: status.app }),
		...(message ? { message } : {}),
	};
}

/** What a surface away from the terminal may repeat: a running program saying
 * it waits on its user. A failure is a result, so it stays on the pane. Without
 * a live stream the last report may be long over, so `observed === false` makes
 * no claim, the rule Host agent state already follows. */
export function waitingProgramStatusNotice(
	runtime: Pick<HmuxAgentRuntimeState, "lifecycle" | "programStatus"> | undefined,
	observed: boolean | undefined,
): ProgramStatusNotice | undefined {
	if (observed === false || runtime?.lifecycle !== "running") return undefined;
	const notice = programStatusNotice(runtime.programStatus);
	return notice?.kind === "error" ? undefined : notice;
}

/** What a running program reports it is doing, for a surface away from its
 * terminal that names it as the program's: its own words, without
 * formatting characters. Nothing once it reports anything but work, nor,
 * as for a wait, from a snapshot no live stream supports. */
export function workingProgramMessage(
	runtime: Pick<HmuxAgentRuntimeState, "lifecycle" | "programStatus"> | undefined,
	observed: boolean | undefined,
): string | undefined {
	if (
		observed === false ||
		runtime?.lifecycle !== "running" ||
		runtime.programStatus?.state !== "working"
	)
		return undefined;
	return programReport(runtime.programStatus.message);
}

/** One line for Work and its phone catalog. Bound it like a notice (280
 * Unicode code points), before either screen fits it to the space left. */
export function programReport(value: unknown): string | undefined {
	if (typeof value !== "string") return undefined;
	const line: string[] = [];
	for (const character of value) {
		if (/\p{White_Space}/u.test(character)) {
			if (line.length && line[line.length - 1] !== " ") line.push(" ");
			continue;
		}
		if (character === "\ufe0e" || character === "\ufe0f") {
			if (!line.length || line[line.length - 1] === " ") continue;
		} else if (isUnsafeDisplayCharacter(character) || /[\p{Cs}\p{Default_Ignorable_Code_Point}]/u.test(character)) {
			continue;
		}
		// Only another visible character makes this a cut, not trailing space.
		if (line.length >= 280) return `${line.slice(0, 279).join("").trimEnd()}…`;
		line.push(character);
	}
	return line.join("").trimEnd() || undefined;
}

/** Whether a program's message reads as words for its person rather than a
 * label for its state. Programs report both: "Which branch?" or "approve
 * Bash: ./scripts/build.sh" say something, while "dialog open" only names
 * the wait a surface already states in its own words. A label is lowercase
 * words alone; a capital, a digit or punctuation makes words, and so does a
 * script without letter case. */
export function readableProgramMessage(message: string): boolean {
	return !/^[\p{Ll}\s]+$/u.test(message);
}
