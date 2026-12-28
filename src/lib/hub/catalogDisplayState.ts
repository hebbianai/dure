// How the live catalog spells a row's display state between the desktop that
// derives it and the phones that read it. The one owner of that mapping: the
// desktop writes through `catalogDisplayState`, the phone reads through
// `presentedDisplayState`. It imports no store, i18n or React, so the
// phone's build shares it.
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";

/** What the catalog may carry as a display state: every state a phone
 * already knows. An older phone indexes its status table by it, so a state
 * it does not know would fail its whole home. */
type CatalogDisplayStateValue = Exclude<
	AgentDisplayState,
	"signedOut" | "limit"
>;

export interface CatalogDisplayState {
	readonly displayState?: CatalogDisplayStateValue;
	/** Beside `displayState: "input"`: the wait is a sign-in. */
	readonly signedOut?: true;
	/** Beside `displayState: "error"`: a usage or rate limit stopped the turn (#4724). */
	readonly atLimit?: true;
}

/** A signed-out agent travels as the input wait every phone already lists
 * under Needs you, plus `signedOut` for a phone that names the sign-in, so
 * an older phone still shows that someone is needed. A usage-limit stop
 * travels as `error` plus `atLimit` for the same reason (#4724). */
export function catalogDisplayState(
	state: AgentDisplayState | undefined,
): CatalogDisplayState {
	if (state === "signedOut") return { displayState: "input", signedOut: true };
	if (state === "limit") return { displayState: "error", atLimit: true };
	return { displayState: state };
}

/** The display state a catalog row stands for. */
export function presentedDisplayState(
	presentation: CatalogDisplayState,
): AgentDisplayState | undefined {
	if (presentation.signedOut === true && presentation.displayState === "input") {
		return "signedOut";
	}
	if (presentation.atLimit === true && presentation.displayState === "error") {
		return "limit";
	}
	return presentation.displayState;
}
