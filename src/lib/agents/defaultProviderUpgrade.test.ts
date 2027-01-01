import { describe, expect, it, vi } from "vitest";
import type { BackendLoginRegistry } from "@/lib/agents/backendLoginRegistry";
import { upgradedDefaultProvider } from "@/lib/agents/defaultProviderUpgrade";
import type { Provider } from "@/types";

const providers: Provider[] = ["claude", "codex", "antigravity"];
const empty: BackendLoginRegistry = { profiles: [], names: null, policy: null, logins: null };
const complete = () => new Map(providers.map((provider) => [provider, empty]));
const account = { provider: "codex" as const, name: "One", dir: "/fixture/codex-one", id: "one" };
const yes = { status: "authenticated" as const };
const no = { status: "unauthenticated" as const };

describe("the previous Auto choice", () => {
	it("waits for every registry before checking identities", async () => {
		const read = vi.fn(async () => yes);
		const incomplete = complete();
		incomplete.delete("antigravity");
		expect(await upgradedDefaultProvider(providers, providers, incomplete, [], "/fixture", read, providers)).toBe("pending");
		expect(read).not.toHaveBeenCalled();
	});
	it("pins the former default with two confirmed services even when a third cannot be checked", async () => {
		const all: Provider[] = [...providers, "kimi"];
		const registries = complete();
		registries.set("kimi", empty);
		const accounts = [{ ...account, provider: "kimi" as const, dir: "/fixture/kimi-one" }];
		const read = async (provider: Provider) => provider === "kimi" ? { status: "unknown" as const } : yes;
		expect(await upgradedDefaultProvider(all, all, registries, accounts, "/fixture", read, ["kimi"])).toBe("kimi");
		expect(await upgradedDefaultProvider(all, [], registries, accounts, "/fixture", read, [])).toBe("pending");
	});
	it("waits for install detection and counts only confirmed services when a registry fails", async () => {
		const failed = new Set<Provider>(["antigravity"]);
		const read = vi.fn(async () => yes);
		expect(await upgradedDefaultProvider(providers, providers, complete(), [], "/fixture",
			read, undefined, failed)).toBe("pending");
		expect(read).not.toHaveBeenCalled();
		expect(await upgradedDefaultProvider(providers, providers, complete(), [], "/fixture",
			read, ["codex"], failed)).toBe("codex");
		expect(await upgradedDefaultProvider(providers, providers, complete(), [], "/fixture",
			async (provider) => provider === "claude" ? yes : no, ["codex"], failed)).toBe("pending");
	});
	it("does not count two confirmed logins on one service while a second service is uncertain", async () => {
		expect(await upgradedDefaultProvider(providers, providers, complete(), [account], "/fixture",
			async (provider) => provider === "codex" ? yes : { status: "unknown" }, providers)).toBe("pending");
	});
	it("counts services once even when two logins are signed in", async () => {
		expect(await upgradedDefaultProvider(providers, providers, complete(), [account], "/fixture",
			async (provider) => provider === "codex" ? yes : no, providers)).toBe("auto");
	});
	it("keeps the previous effective provider after every read including a late system login", async () => {
		let answer!: (value: typeof yes) => void;
		const delayed = new Promise<typeof yes>((resolve) => { answer = resolve; });
		const result = upgradedDefaultProvider(providers, ["codex", "claude"], complete(), [], "/fixture",
			async (provider) => provider === "claude" ? delayed : yes, providers);
		answer(yes);
		expect(await result).toBe("codex");
	});
	it("keeps the first installed choice ahead of an uninstalled core provider", async () => {
		expect(await upgradedDefaultProvider(providers, providers, complete(), [], "/fixture",
			async () => yes, ["codex"])).toBe("codex");
	});
	it("never substitutes signed out for unreadable evidence", async () => {
		for (const unknown of [async () => ({ status: "unknown" as const }), async () => { throw new Error(); }]) {
			expect(await upgradedDefaultProvider(providers, providers, complete(), [], "/fixture",
				async (provider) => provider === "claude" ? unknown() : yes, providers)).toBe("pending");
		}
	});
	it("includes a login registered outside the desktop without reading a personal Antigravity home", async () => {
		const registries = complete();
		registries.set("antigravity", { ...empty, profiles: [{
			schemaVersion: 1, providerId: "antigravity", referenceId: "antigravity-two", credentialGeneration: "g1",
		}] });
		const read = vi.fn(async (provider: Provider, dir?: string) =>
			provider === "claude" || dir === "/fixture/antigravity-two" ? yes : no);
		expect(await upgradedDefaultProvider(providers, providers, registries, [], "/fixture", read, providers)).toBe("claude");
		expect(read).not.toHaveBeenCalledWith("antigravity", undefined);
	});
});
