/**
 * That an agent goes on by itself after a fault that passes (#4529), as the
 * card above a conversation's box (`talkAsk.ts`) and the agent's own chat
 * (`agentChatFailureRow.ts`) say it: why it was cut off, when it goes on, and
 * the desktop's two choices where the computer takes them from the phone.
 */

import { clockTimeLabel } from "@/lib/ui/clockTime";
import { element } from "./dom";
import type { FaultChoiceState, FaultChoices } from "./faultChoices";
import type { FaultWait } from "./homeProjection";
import { currentLanguage, t } from "./i18n";
import type { RequestPresses } from "./requestPress";

export interface GoesOn {
	readonly words: string;
	/** The two choices, for the wait the computer named. */
	readonly choice?: {
		/** Another wait, or another way to it, is another card, also where it
		 * reads the same. */
		readonly key: string;
		/** Why the last press did not go through. */
		readonly problem?: string;
		readonly ways: readonly {
			readonly label: string;
			readonly goOn: boolean;
			readonly off: boolean;
			readonly choose: () => void;
		}[];
	};
}

const FAULT_CAUSE: ReadonlyMap<string | undefined, string> = new Map([
	["connection_lost", "agents.recovery.fault.connectionLost"],
	["overloaded", "agents.recovery.fault.overloaded"],
	["server_error", "agents.recovery.fault.serverError"],
]);

/** What a press that did not go through says. */
const CHOICE_FAILED: Partial<Record<FaultChoiceState, string>> = {
	unavailable: "agentChat.refused.unavailable",
	not_reached: "agentChat.notReached",
};

/** The desktop's sentence (`AgentContinuesLine`): why it was cut off, where
 * its computer says a cause this phone knows, and when it goes on. `hubId`:
 * the computer that named the wait, which alone can settle it. */
export function goesOn(
	wait: FaultWait,
	nowMs: number,
	hubId?: string,
	choices?: FaultChoices,
): GoesOn {
	const when = wait.atMs === undefined
		? t("agents.recovery.goesOnOnceReached")
		: t("agents.recovery.goesOnAt", { time: clockTimeLabel(wait.atMs, currentLanguage(), nowMs) });
	const cause = FAULT_CAUSE.get(wait.cause);
	const words = cause ? t("agents.recovery.afterCause", { cause: t(cause), when }) : when;
	const { attemptId } = wait;
	if (!choices || hubId === undefined || !attemptId) return { words };
	const state = choices.of(attemptId);
	const failure = state && CHOICE_FAILED[state];
	const way = (label: string, goOn: boolean, off: boolean) =>
		({ label: t(label), goOn, off, choose: () => void choices.choose(hubId, attemptId, goOn) });
	return {
		words,
		choice: {
			key: JSON.stringify([hubId, attemptId]),
			...(failure ? { problem: t(failure) } : {}),
			ways: [
				way("agents.recovery.goOnNow", true, state !== undefined && !failure),
				way("agents.recovery.leaveStopped", false, state === "sending" || state === "over"),
			],
		},
	};
}

/** Its choices as buttons that look as `look` says: a card that just came
 * takes no press yet. */
export function choiceButtons(
	choice: NonNullable<GoesOn["choice"]>,
	presses: RequestPresses,
	look: (goOn: boolean) => string,
): HTMLButtonElement[] {
	presses.place([choice.key]);
	return choice.ways.map(({ label, goOn, off, choose }) => {
		const button = element("button", look(goOn), label);
		button.type = "button";
		presses.wire(button, choice.key, () => off, choose);
		return button;
	});
}
