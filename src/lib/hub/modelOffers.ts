// The model each stopped agent can go on with (#4621), as the phone's rows
// offer it, the press a phone sends back, the change that waits, and that the
// agent wasn't told once it had changed.
import { create } from "zustand";
import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import type { HubGoOnUntold, HubModelChangeWait, HubModelOffer } from "@/lib/hub/agentSettingWire";

type ModelOffer =
	| {
			readonly offer: HubModelOffer;
			/** The desktop card's own press. */
			readonly run: () => void;
			readonly waits?: undefined;
	  }
	/** Its change waits: there is nothing to press. */
	| { readonly waits: HubModelChangeWait; readonly offer?: undefined };

/** Agent ID → its offer. Written by `HubModelOffers` alone. */
export const useModelOffers = create<Readonly<Record<string, ModelOffer | undefined>>>(() => ({}));

/** Offers `offered` for the agent until what this returns is called. */
export function offerModel(agentId: string, offered: ModelOffer): () => void {
	useModelOffers.setState({ [agentId]: offered });
	return () => {
		if (useModelOffers.getState()[agentId] === offered) useModelOffers.setState({ [agentId]: undefined });
	};
}

/** Presses the offer a phone saw. Throws once the agent's row offers another
 * one or none, and while the model changes already, which the row says. */
export function pressModelOffer(agentId: string, seen: Pick<HubModelOffer, "stop" | "model">): void {
	const offered = useModelOffers.getState()[agentId];
	if (!offered?.offer || offered.offer.stop !== seen.stop || offered.offer.model !== seen.model || offered.offer.moving)
		throw new Error("This agent doesn't offer that model now");
	offered.run();
}

/** Agent ID → that it runs another model now and the message to go on didn't
 * reach it. Its offer is gone by then: it stands at no limit any more. */
export const useUntoldAgents = create<Readonly<Record<string, HubGoOnUntold | undefined>>>(() => ({}));

export function noteUntold(agentId: string, name: string): void {
	useUntoldAgents.setState({ [agentId]: { name } });
}

/** An agent that works was told since, by whoever wrote to it. */
export function forgetToldAgents(displayStates: Readonly<Record<string, AgentDisplayState | undefined>>): void {
	const told = Object.entries(useUntoldAgents.getState()).filter(([id, untold]) => untold && displayStates[id] === "working");
	if (told.length > 0) useUntoldAgents.setState(Object.fromEntries(told.map(([id]) => [id, undefined])));
}
