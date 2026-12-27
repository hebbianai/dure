import { describe, expect, it, vi } from "vitest";
import type { NamedChildren } from "@/lib/agents/agentManagerLinkSync";
import * as ipc from "@/lib/ipc";
import * as recovery from "@/lib/ipc/dureAccountRecovery";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import type { FailedStart } from "@/lib/work/failedStart";
import {
	installUnlistedManagerListing,
	type UnlistedManagerListingDependencies,
} from "./unlistedManagerListing";

function harness(list: UnlistedManagerListingDependencies["list"]) {
	let managers: readonly string[] = [];
	let listener: (() => void) | undefined;
	let now = 0;
	/** The one pending timeout: when it is due and what it runs. */
	let pending: { at: number; run: () => void } | undefined;
	const deps = {
		readManagers: () => managers,
		subscribe: vi.fn((next: () => void) => {
			listener = next;
			return () => {
				listener = undefined;
			};
		}),
		list: vi.fn(list),
		now: () => now,
		setTimeout: vi.fn((run: () => void, delayMs: number) => {
			pending = { at: now + delayMs, run };
			return 1 as unknown as ReturnType<typeof setTimeout>;
		}),
		clearTimeout: vi.fn(() => {
			pending = undefined;
		}),
	};
	return {
		deps,
		/** When the pending timeout is due, if one is. */
		pendingAt: () => pending?.at,
		/** Time passes until the pending timeout is due, and it runs. */
		fire() {
			const due = pending;
			if (!due) throw new Error("no timeout pending");
			now = due.at;
			pending = undefined;
			due.run();
		},
		/** The Agent list changed, and the forest names these managers now. */
		change(next: readonly string[]) {
			managers = next;
			listener?.();
		},
		at(ms: number) {
			now = ms;
		},
		listening: () => listener !== undefined,
	};
}

const hint = (profile: string) => ({ profile, lead: "local\nlead" });
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

describe("installUnlistedManagerListing", () => {
	it("observes a named login once per server and retires only the recovered server's rows", async () => {
		const h = harness(async (_, scope) => {
			scope?.child?.absent("unmanaged");
			return false;
		});
		const login = { provider: "codex", referenceId: "codex-team" } as const;
		let recovered = false;
		const get = vi.fn(async (_provider: string, authority: FailedStart["authority"]) => ({
			routeAuthority: authority,
			profiles: [{ referenceId: login.referenceId, credentialGeneration: "team" }],
			logins: new Map([["team", { signedIn: recovered && authority.profileId === "build" }]]),
		}));
		const client = vi.spyOn(recovery, "createAccountRecoveryClient")
			.mockReturnValue({ get } as unknown as ReturnType<typeof recovery.createAccountRecoveryClient>);
		const stop = installUnlistedManagerListing({
			...h.deps,
			start: async (profile, agentId) => ({
				is: "failed", updatedAtMs: 1,
				start: { agentId, login, authority: testDureBackendRouteAuthority(profile, "one", profile) } as FailedStart,
			}),
		}, (tell) => tell(new Map([["a", hint("build")], ["b", hint("build")], ["c", hint("other")]])));
		try {
			await settle();
			expect.soft(get).toHaveBeenCalledTimes(2);
			expect(useFailedStarts.getState().starts.size).toBe(3);
			recovered = true;
			h.fire();
			await settle();
			expect.soft(get).toHaveBeenCalledTimes(4);
			expect([...useFailedStarts.getState().starts.keys()]).toEqual(["other\nc"]);
		} finally {
			stop();
			client.mockRestore();
		}
	});

	it("does not prompt a child to sign in on an unknown local Codex identity", async () => {
		const identity = vi.spyOn(ipc, "accountLoginIdentity").mockResolvedValue({ status: "unknown", email: null, plan: null });
		const h = harness(async (_, scope) => {
			scope?.child?.absent("unmanaged");
			return false;
		});
		const authority = testDureBackendRouteAuthority("here", "one");
		const start = async () => ({
			is: "failed" as const, updatedAtMs: 1,
			start: { agentId: "child", authority, login: { provider: "codex" } } as FailedStart,
		});
		h.at(100);
		const stop = installUnlistedManagerListing({ ...h.deps, start }, (tell) => {
			tell(new Map([["child", hint("local")]]));
		});
		try {
			await settle();
			expect(identity).toHaveBeenCalledOnce();
			expect(useFailedStarts.getState().starts.size).toBe(0);
		} finally {
			stop();
			identity.mockRestore();
			useFailedStarts.setState(useFailedStarts.getInitialState(), true);
		}
	});

	it("shares a local login check, backs off while signed out and clears every row on sign-in", async () => {
		const identity = vi.spyOn(ipc, "accountLoginIdentity").mockResolvedValue({ status: "unauthenticated", email: null, plan: null });
		const h = harness(async (_, scope) => {
			scope?.child?.absent("unmanaged");
			return false;
		});
		const authority = testDureBackendRouteAuthority("here", "one");
		const start = vi.fn(async (_: string, agentId: string) => ({
			is: "failed" as const, updatedAtMs: 1,
			start: { agentId, authority, login: { provider: "codex" } } as FailedStart,
		}));
		const named = new Map(Array.from({ length: 10 }, (_, i) => [`child-${i}`, hint("local")] as const));
		h.at(100);
		let announce!: NamedChildren;
		const stop = installUnlistedManagerListing({ ...h.deps, start }, (tell) => { announce = tell; });
		try {
			announce(named);
			await settle();
			expect(useFailedStarts.getState().starts.size).toBe(10);
			expect.soft(identity).toHaveBeenCalledOnce();
			let at = 100;
			for (const minutes of [1, 2, 4, 8, 16, 16]) {
				at += minutes * 60_000;
				expect.soft(h.pendingAt()).toBe(at);
				identity.mockClear();
				h.fire();
				// No zero-delay timer should spin while the identity program runs.
				expect.soft(h.pendingAt()).toBeUndefined();
				await settle();
				expect.soft(identity).toHaveBeenCalledOnce();
			}
			expect(start).toHaveBeenCalledTimes(10);
			useFailedStarts.getState().signedIn(useFailedStarts.getState().starts.get("local\nchild-0")!);
			expect(useFailedStarts.getState().starts.size).toBe(0);
			expect(h.pendingAt()).toBeUndefined();
			// A later batch must not reuse the signed-out result from before the click.
			identity.mockResolvedValue({ status: "authenticated", email: null, plan: null });
			announce(new Map([...named, ["late", hint("local")]]));
			await settle();
			expect(useFailedStarts.getState().starts.size).toBe(0);
		} finally {
			stop();
			identity.mockRestore();
			useFailedStarts.setState(useFailedStarts.getInitialState(), true);
		}
	});

	it("rechecks an old snapshot on a later naming without polling ended children", async () => {
		const h = harness(async (_, scope) => {
			scope?.child?.absent("ended");
			return false;
		});
		let announce!: NamedChildren;
		const named = new Map([["child", hint("local")]]);
		const stop = installUnlistedManagerListing(h.deps, (tell) => { announce = tell; });
		try {
			announce(named);
			await settle();
			expect(h.pendingAt()).toBeUndefined();
			h.at(16 * 60_000);
			announce(new Map());
			announce(named);
			await settle();
			expect(h.deps.list).toHaveBeenCalledTimes(2);
		} finally {
			stop();
		}
	});

	it("finds a child that came back while the feed was down, with one more reading", async () => {
		let lives = false;
		const h = harness(async (_, scope) => {
			if (!lives) scope?.child?.absent("ended");
			return lives;
		});
		let announce!: NamedChildren;
		const named = new Map([["child", hint("local")]]);
		const stop = installUnlistedManagerListing(h.deps, (tell) => { announce = tell; });
		try {
			announce(named);
			await settle();
			lives = true;
			h.at(5 * 60_000);
			announce(new Map());
			announce(named);
			await settle();
			expect(h.deps.list).toHaveBeenCalledTimes(1);
			expect(h.pendingAt()).toBe(16 * 60_000);
			h.fire();
			await settle();
			expect(h.deps.list).toHaveBeenCalledTimes(2);
			expect(h.pendingAt()).toBeUndefined();
		} finally {
			stop();
		}
	});

	it("lists 300 children once, one at a time on each backend, even after a reconnect", async () => {
		const named = new Map(Array.from({ length: 300 }, (_, i) => [String(i), hint(i % 2 ? "local" : "build")] as const));
		const active = new Set<string>();
		let peak = 0;
		const overlaps: string[] = [];
		const h = harness(async (id, scope) => {
			const profile = scope!.child!.profile;
			if (active.has(profile)) overlaps.push(id);
			active.add(profile);
			peak = Math.max(peak, active.size);
			await Promise.resolve();
			active.delete(profile);
			scope!.child!.absent("ended");
			return false;
		});
		let announce!: NamedChildren;
		const stop = installUnlistedManagerListing(h.deps, (tell) => { announce = tell; });
		try {
			announce(named);
			await settle();
			expect(h.deps.list).toHaveBeenCalledTimes(300);
			expect(peak).toBe(2);
			expect.soft(overlaps).toHaveLength(0);
			announce(new Map());
			announce(named);
			await settle();
			expect(h.deps.list).toHaveBeenCalledTimes(300);
			// An ended ID on another backend says nothing about this one.
			announce(new Map([["1", hint("build")]]));
			await settle();
			expect(h.deps.list).toHaveBeenCalledTimes(301);
		} finally {
			stop();
		}
	});

	it("keeps the receipt time and Remove confirmation until the next answer", async () => {
		const h = harness(async (_, scope) => {
			scope?.child?.absent("unmanaged");
			return false;
		});
		let announce!: NamedChildren;
		const named = new Map([["child", hint("local")]]);
		const key = "local\nchild";
		const failed = { agentId: "child", name: "Review", login: { provider: "codex" },
			authority: { profileId: "local", target: { source: "local" } } } as FailedStart;
		const answer = { is: "failed", updatedAtMs: 123, start: failed };
		const start = vi.fn().mockResolvedValue(answer);
		h.at(1_000);
		const stop = installUnlistedManagerListing({ ...h.deps, start }, (tell) => { announce = tell; });
		const row = () => useFailedStarts.getState().starts.get(key);
		try {
			announce(named);
			await settle();
			expect.soft(row()?.unlisted?.sinceMs).toBe(123);
			useFailedStarts.getState().ask(key);
			let finish!: (value: typeof answer) => void;
			start.mockReturnValue(new Promise<typeof answer>((resolve) => { finish = resolve; }));
			announce(new Map());
			await settle();
			announce(named);
			await settle();
			expect.soft(row()).toBeDefined();
			expect.soft(useFailedStarts.getState().confirming).toBe(key);
			finish(answer);
			await settle();
			expect.soft(useFailedStarts.getState().confirming).toBe(key);
			start.mockResolvedValue({ is: "other" });
			announce(new Map());
			announce(named);
			await settle();
			expect(row()).toBeUndefined();
			expect(useFailedStarts.getState().confirming).toBeNull();
		} finally {
			stop();
		}
	});

	it("does not reinstate an answered remote login on reconnect or suppress a later failure", async () => {
		const h = harness(async (_, scope) => {
			scope?.child?.absent("unmanaged");
			return false;
		});
		let announce!: NamedChildren;
		const named = new Map([["child", hint("server")]]);
		const failed = {
			agentId: "child", operationId: "remote-start", name: "Review", lastSequence: 3,
			login: { provider: "codex", referenceId: "codex-team" },
			authority: {
				schemaVersion: 1, profileId: "server", revision: "rev", backend: { id: "server", generation: "one" },
				target: { source: "ssh", hostId: "server", remote: { host: "example.test", port: 22, user: "dev" } },
			},
		} as FailedStart;
		const start = vi.fn().mockResolvedValue({ is: "failed", start: failed, updatedAtMs: 1 });
		const stop = installUnlistedManagerListing({ ...h.deps, start }, (tell) => { announce = tell; });
		const shown = () => useFailedStarts.getState().starts.has("server\nchild");
		try {
			announce(named);
			await settle();
			expect(shown()).toBe(true);
			useFailedStarts.getState().signedIn(failed);
			expect(shown()).toBe(false);
			announce(new Map());
			announce(named);
			await settle();
			expect(shown()).toBe(false);
			start.mockResolvedValue({ is: "failed", start: { ...failed, lastSequence: 5 }, updatedAtMs: 3 });
			announce(new Map());
			announce(named);
			await settle();
			expect(shown()).toBe(true);
		} finally {
			stop();
			useFailedStarts.setState(useFailedStarts.getInitialState(), true);
		}
	});

	it("shares the listing wait, retires an ended child and clears a sign-in when the start changes", async () => {
		let announce!: NamedChildren;
		let changing = true;
		const h = harness(async (id, scope) => {
			if (!changing) scope?.child?.absent(id === "ended" ? "ended" : "unmanaged");
			return false;
		});
		const failed = {
			name: "Review", agentId: "child", login: { provider: "codex", referenceId: "codex-team" }, onlyRemove: true,
			authority: testDureBackendRouteAuthority("server", "one", "server"),
		} as FailedStart;
		const start = vi.fn().mockResolvedValue({ is: "failed", start: failed, updatedAtMs: 1 });
		const stop = installUnlistedManagerListing({ ...h.deps, start }, (tell) => { announce = tell; });
		announce(new Map([["ended", hint("local")], ["child", hint("server")]]));
		await settle();
		expect(h.pendingAt()).toBe(60_000);
		changing = false;
		h.fire();
		await settle();
		expect(start).toHaveBeenCalledExactlyOnceWith("server", "child");
		expect(useFailedStarts.getState().starts.get("server\nchild")).toMatchObject(failed);
		// The login is checked on the same timer without reading the Run again.
		expect(h.pendingAt()).toBe(120_000);
		h.fire();
		await settle();
		expect(start).toHaveBeenCalledOnce();
		start.mockResolvedValue({ is: "other" });
		announce(new Map());
		await settle();
		expect(useFailedStarts.getState().starts.has("server\nchild")).toBe(false);
		expect(h.pendingAt()).toBeUndefined();
		stop();
	});

	it("expires a failed login at one day and stops counting a folder as soon as launch resumes", async () => {
		const h = harness(async (_, scope) => {
			scope?.child?.absent("unmanaged");
			return false;
		});
		const day = 24 * 60 * 60_000;
		h.at(day);
		let answered = false;
		const failed = {
			name: "Team", agentId: "login", login: { provider: "codex", referenceId: "codex-team" },
			authority: testDureBackendRouteAuthority("server", "one", "server"),
		} as FailedStart;
		const stop = installUnlistedManagerListing({
			...h.deps,
			start: async (_, id) => id === "login" ? { is: "failed", start: failed, updatedAtMs: 500 }
				: answered ? { is: "starting" } : { is: "waits", name: "Folder", updatedAtMs: 0 },
		}, (tell) => tell(new Map([["login", hint("server")], ["held", hint("server")]])));
		try {
			await settle();
			expect(useFailedStarts.getState().starts.has("server\nlogin")).toBe(true);
			expect.soft(h.pendingAt()).toBe(day + 500);
			h.fire();
			await settle();
			expect(useFailedStarts.getState().starts.has("server\nlogin")).toBe(false);
			expect(useFailedStarts.getState().waits.has("server\nheld")).toBe(true);
			answered = true;
			useFailedStarts.getState().questionsChanged();
			await settle();
			expect(useFailedStarts.getState().waits.has("server\nheld")).toBe(false);
		} finally {
			stop();
		}
	});

	it("lists each manager the forest names, once it is named", async () => {
		const h = harness(async () => true);
		h.change(["area-lead"]);
		installUnlistedManagerListing(h.deps);
		await settle();
		expect(h.deps.list).toHaveBeenCalledWith("area-lead");
		h.change(["chat-lead"]);
		await settle();
		expect(h.deps.list.mock.calls).toEqual([["area-lead"], ["chat-lead"]]);
	});

	it("asks once while a listing is on its way", async () => {
		let finish: (listed: boolean) => void = () => undefined;
		const h = harness(() => new Promise<boolean>((resolve) => (finish = resolve)));
		installUnlistedManagerListing(h.deps);
		h.change(["area-lead"]);
		h.change(["area-lead"]);
		expect(h.deps.list).toHaveBeenCalledOnce();
		finish(true);
		await settle();
	});

	it("asks again for one it couldn't list after a wait that doubles, up to sixteen minutes", async () => {
		const h = harness(async () => false);
		installUnlistedManagerListing(h.deps);
		h.change(["gone-lead"]);
		await settle();
		const asked = () => h.deps.list.mock.calls.length;
		// Due after one minute, then two, four, eight, sixteen, sixteen.
		let at = 0;
		for (const wait of [60_000, 120_000, 240_000, 480_000, 960_000, 960_000]) {
			const before = asked();
			h.at(at + wait - 1);
			h.change(["gone-lead"]);
			await settle();
			expect(asked()).toBe(before);
			at += wait;
			h.at(at);
			h.change(["gone-lead"]);
			await settle();
			expect(asked()).toBe(before + 1);
		}
	});

	it("waits after a failed read as after a manager it couldn't list", async () => {
		const h = harness(async () => {
			throw new Error("backend unavailable");
		});
		installUnlistedManagerListing(h.deps);
		h.change(["area-lead"]);
		await settle();
		h.change(["area-lead"]);
		await settle();
		expect(h.deps.list).toHaveBeenCalledOnce();
		h.at(60_000);
		h.change(["area-lead"]);
		await settle();
		expect(h.deps.list).toHaveBeenCalledTimes(2);
	});

	it("asks again when the wait ends, though the Agent list stays the same", async () => {
		let listed = false;
		const h = harness(async () => listed);
		h.change(["area-lead"]);
		installUnlistedManagerListing(h.deps);
		await settle();
		expect(h.pendingAt()).toBe(60_000);
		h.fire();
		await settle();
		expect(h.deps.list).toHaveBeenCalledTimes(2);
		expect(h.pendingAt()).toBe(60_000 + 120_000);
		listed = true;
		h.fire();
		await settle();
		expect(h.deps.list).toHaveBeenCalledTimes(3);
		// Listed: nothing waits, so no timeout runs.
		expect(h.pendingAt()).toBeUndefined();
	});

	it("drops the wait of a manager the forest no longer names", async () => {
		const h = harness(async () => false);
		installUnlistedManagerListing(h.deps);
		h.change(["area-lead"]);
		await settle();
		expect(h.pendingAt()).toBe(60_000);
		// Listed some other way, as by dure runs open.
		h.change([]);
		expect(h.pendingAt()).toBeUndefined();
	});

	it("stops its timeout once stopped", async () => {
		const h = harness(async () => false);
		const stop = installUnlistedManagerListing(h.deps);
		h.change(["area-lead"]);
		await settle();
		expect(h.pendingAt()).toBe(60_000);
		stop();
		expect(h.pendingAt()).toBeUndefined();
	});

	it("stops following the Agent list once stopped", async () => {
		const h = harness(async () => false);
		const stop = installUnlistedManagerListing(h.deps);
		stop();
		expect(h.listening()).toBe(false);
		h.change(["area-lead"]);
		await settle();
		expect(h.deps.list).not.toHaveBeenCalled();
	});
});
