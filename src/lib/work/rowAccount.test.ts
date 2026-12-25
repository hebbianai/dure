import { describe, expect, it } from "vitest";
import { rowAccountNeed } from "@/lib/work/rowAccount";

const RESET = 1_800_000_000_000;

describe("rowAccountNeed (#3901)", () => {
	it("names no account by default, whatever the agent does", () => {
		for (const state of ["working", "waiting", "input", "blocked", "error", "exited", undefined] as const) {
			expect(rowAccountNeed({ state, recovery: {} })).toBeUndefined();
		}
	});

	it("names it at its usage limit: stopped there, or waiting for the reset", () => {
		const stopped = { limitResetsAtMs: RESET };
		expect(rowAccountNeed({ state: "error", recovery: stopped })).toEqual({ kind: "limit", note: stopped });
		const waits = { continuesAtMs: RESET };
		expect(rowAccountNeed({ state: "error", recovery: waits })).toEqual({ kind: "limit", note: waits });
		// A limit that stopped it once says nothing after the agent went on,
		// and one it waited on says nothing once it works again.
		expect(rowAccountNeed({ state: "waiting", recovery: stopped })).toBeUndefined();
		expect(rowAccountNeed({ state: "working", recovery: waits })).toBeUndefined();
	});

	it("names it when it is signed out, also for a provider that exited at its sign-in screen", () => {
		expect(rowAccountNeed({ state: "signedOut", recovery: {} })).toEqual({ kind: "signed_out" });
		expect(rowAccountNeed({ state: "exited", signInExit: true, recovery: {} })).toEqual({ kind: "signed_out" });
	});

	it("names where a pending switch goes: the queued one's target, or that recovery is moving it", () => {
		expect(
			rowAccountNeed({ state: "working", recovery: {}, queuedSwitch: { targetCredentialId: "acc-spare" } }),
		).toEqual({ kind: "switch", target: "acc-spare" });
		// Back to the provider's own login is a target too.
		expect(
			rowAccountNeed({ state: "working", recovery: {}, queuedSwitch: { targetCredentialId: null } }),
		).toEqual({ kind: "switch", target: null });
		const moving = { switchingAccount: true as const };
		expect(rowAccountNeed({ state: "connecting", recovery: moving })).toEqual({ kind: "switch", note: moving });
	});

	it("says where the agent goes before what is wrong with the account it leaves", () => {
		expect(
			rowAccountNeed({
				state: "signedOut",
				recovery: { limitResetsAtMs: RESET },
				queuedSwitch: { targetCredentialId: "acc-spare" },
			}),
		).toEqual({ kind: "switch", target: "acc-spare" });
	});
});
