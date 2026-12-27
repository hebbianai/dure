import { describe, expect, it } from "vitest";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";
import {
	backendKeepsCurrentLogin,
	KEEP_CURRENT_LOGIN_CAPABILITY,
	keptLoginOf,
} from "./keepCurrentLogin";

describe("backendKeepsCurrentLogin (#3836)", () => {
	const profiles = [
		testDureBackendProfile("local", "local"),
		testDureBackendProfile("old", "ssh", {
			missingCapabilities: [KEEP_CURRENT_LOGIN_CAPABILITY],
		}),
		testDureBackendProfile("foreign", "ssh", { protocolSupported: false }),
	];
	const list = async () => profiles;

	it("is true only for a backend that declared it and speaks this app's protocol", async () => {
		expect(await backendKeepsCurrentLogin("local", list)).toBe(true);
		expect(await backendKeepsCurrentLogin("old", list)).toBe(false);
		expect(await backendKeepsCurrentLogin("foreign", list)).toBe(false);
	});

	// Unknown is never "needs an update": the menu then says what it says today.
	it("can't tell for an agent with no backend, an unknown backend, or unread profiles", async () => {
		expect(await backendKeepsCurrentLogin(undefined, list)).toBeUndefined();
		expect(await backendKeepsCurrentLogin("missing", list)).toBeUndefined();
		expect(
			await backendKeepsCurrentLogin("local", async () => {
				throw new Error("profiles unavailable");
			}),
		).toBeUndefined();
	});
});

describe("keptLoginOf (#3836)", () => {
	const stay = {
		pickedId: "home",
		referenceId: "home",
		current: { id: "home" },
		waiting: { accountId: "work", keepsCurrent: true },
		underWay: true,
	} as const;

	it("keeps the login the agent runs on, named as its runtime names it", () => {
		expect(keptLoginOf(stay)).toBe("home");
		// A remote login can carry several IDs: the menu names the choice.
		expect(keptLoginOf({ ...stay, referenceId: "home-dir" })).toBe("home-dir");
	});

	it("keeps nothing for any other pick, which switches as before", () => {
		expect(keptLoginOf({ ...stay, pickedId: "work" })).toBeUndefined();
		expect(keptLoginOf({ ...stay, underWay: false })).toBeUndefined();
		expect(
			keptLoginOf({ ...stay, waiting: { accountId: "work" } }),
		).toBeUndefined();
		expect(
			keptLoginOf({
				...stay,
				waiting: { accountId: "work", keepsCurrent: false },
			}),
		).toBeUndefined();
		expect(
			keptLoginOf({
				...stay,
				waiting: { accountId: "home", keepsCurrent: true },
			}),
		).toBeUndefined();
		expect(keptLoginOf({ ...stay, referenceId: undefined })).toBeUndefined();
		expect(keptLoginOf({ ...stay, current: undefined })).toBeUndefined();
	});
});
