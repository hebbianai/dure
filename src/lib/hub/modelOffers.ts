// The model each stopped agent can go on with (#4621), as the phone's rows
// offer it, the press a phone sends back, and the change that waits.
import { create } from "zustand";
import type { HubModelChangeWait, HubModelOffer } from "@/lib/hub/agentSettingWire";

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
