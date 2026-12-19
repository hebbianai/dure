import { afterEach, beforeEach, expect, it } from "vitest";
import {
	installAccountServersLeft,
	noteSwitchByHand,
	useAccountServersLeft,
} from "@/lib/agents/accountServersLeft";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

const on = (account: string | undefined) =>
	useStore.setState({
		agents: [
			agentFixture({
				id: "a",
				executionProfile: account
					? {
							kind: "credential_reference",
							reference_id: account,
							credential_generation: "g1",
						}
					: { kind: "provider_default" },
			}),
		],
	});
const left = () => useAccountServersLeft.getState().byAgent.a;
let stop: () => void;
beforeEach(() => {
	useAccountServersLeft.setState({ byAgent: {} });
	on("work");
	stop = installAccountServersLeft();
});
afterEach(() => {
	stop();
	useStore.setState({ agents: [] });
});

it("remembers the account a switch left that nobody made in the menu", () => {
	on("work");
	expect(left()).toBeUndefined();
	on("personal");
	expect(left()).toEqual({ from: "work", to: "personal", notCopied: [] });
	// The default account has no servers of its own to leave or to take.
	on(undefined);
	expect(left()).toBeUndefined();
	on("work");
	expect(left()).toBeUndefined();
});

it("says nothing after a switch by hand, and no longer than for that one", () => {
	noteSwitchByHand("a", "personal");
	on("personal");
	expect(left()).toBeUndefined();
	on("work");
	expect(left()).toMatchObject({ from: "personal", to: "work" });
	useAccountServersLeft.getState().set("a", undefined);
	noteSwitchByHand("a", "personal");
	noteSwitchByHand("a");
	on("personal");
	expect(left()).toMatchObject({ from: "work", to: "personal" });
});
