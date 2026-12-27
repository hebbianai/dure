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

/** `goes_on`: it goes on as soon as its provider answers. */
export type FaultChoiceState = "sending" | "goes_on" | "failed";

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
	readonly readAgain: () => Promise<void>;
	readonly settle?: typeof settleFault;
}): FaultChoices {
	const settle = port.settle ?? settleFault;
	const choices = new Map<string, FaultChoiceState>();
	const put = (attemptId: string, state: FaultChoiceState | undefined) => {
		if (state) choices.set(attemptId, state);
		else choices.delete(attemptId);
		port.changed();
	};
	return {
		of: (attemptId) => choices.get(attemptId),
		async choose(hubId, attemptId, goOn) {
			if (choices.get(attemptId) === "sending") return;
			put(attemptId, "sending");
			const answer = await settle(hubId, attemptId, goOn).catch(() => undefined);
			if (!answer || answer.outcome === "unavailable") return put(attemptId, "failed");
			// The buttons stay off until the list says what holds now.
			await port.readAgain().catch(() => {});
			put(attemptId, goOn && answer.outcome === "settled" ? "goes_on" : undefined);
		},
	};
}
