/**
 * What the person chose for an agent that goes on by itself after a fault that
 * passes (#4529): it goes on now, or stays stopped, as with the desktop's two
 * buttons.
 *
 * The computer decides (`SettleFaultV1`). The phone names only the wait its
 * row named, and offers the choice only where a row names one. What holds
 * after a press is what the computer lists then, also when it came too late.
 */

import { invoke } from "./invokeCommand";

/** Rust `FaultChoiceOutcome`. `over`: that wait had ended, so nothing changed. */
export interface FaultChoiceAnswer {
	outcome: "settled" | "over" | "unavailable";
}

/** `goes_on`: it goes on as soon as its provider answers. `over`: nothing is
 * left to choose, and the computer's next list says what holds. The press did
 * not go through for the last two: the computer could not do it, or no answer
 * came. */
export type FaultChoiceState = "sending" | "goes_on" | "over" | "unavailable" | "not_reached";

export interface FaultChoices {
	/** What became of this phone's press for the wait `attemptId`, if any. */
	of(attemptId: string): FaultChoiceState | undefined;
	choose(hubId: string, attemptId: string, goOn: boolean): Promise<void>;
}

const settleFault = (hubId: string, attemptId: string, goOn: boolean) =>
	invoke<FaultChoiceAnswer>("hub_settle_fault", { id: hubId, input: { attemptId, goOn } });

export function createFaultChoices(port: {
	readonly changed: () => void;
	/** Reads the computers' lists again. */
	readonly readAgain: () => void;
	readonly settle?: typeof settleFault;
}): FaultChoices {
	const settle = port.settle ?? settleFault;
	const choices = new Map<string, FaultChoiceState>();
	const put = (attemptId: string, state: FaultChoiceState) => {
		choices.set(attemptId, state);
		port.changed();
	};
	return {
		of: (attemptId) => choices.get(attemptId),
		async choose(hubId, attemptId, goOn) {
			if (choices.get(attemptId) === "sending") return;
			put(attemptId, "sending");
			const outcome = await settle(hubId, attemptId, goOn).then((answer) => answer.outcome, () => "not_reached" as const);
			put(attemptId, outcome !== "settled" ? outcome : goOn ? "goes_on" : "over");
			// Also after a failure: the answer may have been lost, not the choice.
			port.readAgain();
		},
	};
}
