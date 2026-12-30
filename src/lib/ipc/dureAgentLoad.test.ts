import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { currentLang, setLang } from "@/lib/i18n";
import { loadSenderRows, loadSenders } from "@/lib/agents/agentLoad";
import { assert, expect, it, vi } from "vitest";
import { reduceAgentContext } from "./dureAgentContext";
import { readAgentLoad } from "./dureAgentLoad";
import { agentRuntimeBackendEnvelope } from "@/test/dureAgentRuntimeFixtures";

it("an older backend without the load capability contributes nothing", async () => {
	const invoke = vi.fn().mockRejectedValue({
		code: "backend_transport_capability_missing",
		message: "missing",
		details: { capability: "agent_runtime.load.v1" },
	});
	expect(
		await readAgentLoad("local", "child", undefined, invoke),
	).toBeUndefined();
});

it("uses the running backend and the person's midnight on either side of a day change", async () => {
	const envelope = agentRuntimeBackendEnvelope();
	const invoke = vi
		.fn()
		.mockResolvedValue({ ...envelope, result: { schemaVersion: 1 } });
	vi.useFakeTimers();
	try {
		for (const hour of [23, 24]) {
			const now = new Date(2026, 11, 27, hour, 0);
			vi.setSystemTime(now);
			await readAgentLoad(
				envelope.routeAuthority.profileId,
				"child",
				undefined,
				invoke,
			);
			expect(invoke.mock.lastCall?.[1]).toMatchObject({
				operation: "agent_runtime.load.v1",
				body: {
					schemaVersion: 1,
					agentId: "child",
					dayStartMs: now.setHours(0, 0, 0, 0),
				},
			});
		}
	} finally {
		vi.useRealTimers();
	}
});

it.each([undefined, "future"])(
	"keeps server load facts when the line is absent or unknown (%s)",
	async (line) => {
		const fact = {
			heldUpSeconds: 2701,
			todayHeldUpSeconds: 2701,
			todayCompactionCount: 1,
			episode: "one",
			untilMs: 1800000000000,
		};
		const invoke = vi.fn().mockResolvedValue({
			...agentRuntimeBackendEnvelope(),
			routeAuthority: testDureBackendRouteAuthority(
				"dure-local",
				"backend-1",
				"remote-a",
			),
			result: {
				schemaVersion: 1,
				load: {
					...fact,
					line,
					handover: { state: "waiting", episode: "handover" },
				},
			},
		});
		expect(
			await readAgentLoad("remote-a", "remote-child", "one", invoke),
		).toEqual(fact);
		expect(invoke.mock.lastCall?.[1]).toMatchObject({
			route: { kind: "selected", profileId: "remote-a" },
			body: { agentId: "remote-child", hideEpisode: "one" },
		});
	},
);

it("rejects a malformed sender from a newer backend", async () => {
	const invoke = vi.fn().mockResolvedValue({
		...agentRuntimeBackendEnvelope(),
		result: {
			schemaVersion: 1,
			load: {
				heldUpSeconds: 0,
				episode: "episode",
				todayCompactionCount: 0,
				todayHeldUpSeconds: 0,
				untilMs: 1800000000000,
				line: "messages",
				messageCount: 52,
				senders: [{ kind: "agent", name: {}, count: 52 }],
			},
		},
	});
	expect(
		await readAgentLoad("local", "agent", undefined, invoke),
	).toBeUndefined();
});

it("keeps load facts without an episode and counts unknown senders only in the total", async ({
	onTestFinished,
}) => {
	const language = currentLang();
	onTestFinished(() => setLang(language));
	setLang("en");
	const load = {
		todayCompactionCount: 1,
		todayHeldUpSeconds: 4,
		heldUpSeconds: 0,
		untilMs: 0,
		messageCount: 15,
		senders: [
			{ kind: "future", name: "new source", count: 7 },
			{ kind: "person", name: "ignored", count: 4 },
			{ kind: "agent", name: "editor", count: 3 },
			{ kind: "agent", count: 1 },
		],
	};
	const invoke = vi.fn().mockResolvedValue({
		...agentRuntimeBackendEnvelope(),
		result: { schemaVersion: 1, load },
	});
	const facts = await readAgentLoad("local", "agent", undefined, invoke);
	assert.isDefined(facts);
	expect(facts.todayCompactionCount).toBe(1);
	expect(facts).not.toHaveProperty("episode");
	expect(facts.messageCount).toBe(15);
	expect(loadSenderRows(facts)).toEqual([
		{ label: "You", count: 4 },
		{ label: "editor", count: 3 },
		{ label: "No sender named", count: 8 },
	]);
	expect(
		loadSenders(facts)
			?.map((part) => part.text)
			.join(""),
	).toBe("In that time it got 15 messages: 4 from you, 3 from editor and 8 with no sender named.");
});

it("only accepts the local handover receipt for the selected agent", async () => {
	const result = {
		schemaVersion: 1,
		action: "handover",
		agentId: "a",
		state: "waiting",
		episode: "handover",
	};
	const invoke = vi
		.fn()
		.mockResolvedValue({ ...agentRuntimeBackendEnvelope(), result });
	expect(await reduceAgentContext("a", invoke)).toEqual({
		state: "waiting",
		episode: "handover",
	});
	expect(invoke.mock.lastCall?.[1]).toMatchObject({
		operation: "agent_runtime.reduce_context.v1",
		body: { schemaVersion: 1, action: "handover", agentId: "a" },
	});
	await expect(reduceAgentContext("b", invoke)).rejects.toThrow(
		"agent_load_response_invalid",
	);
});

it("keeps the resend decision local and tied to the retained answer", async () => {
	const invoke = vi.fn().mockResolvedValue({
		...agentRuntimeBackendEnvelope(),
		result: {
			schemaVersion: 1,
			agentId: "a",
			action: "resend",
			state: "queued",
		},
	});
	expect(await reduceAgentContext("a", invoke, "attempt")).toEqual({
		state: "queued",
	});
	expect(invoke.mock.calls[0][1].body).toEqual({
		schemaVersion: 1,
		agentId: "a",
		action: "resend",
		episode: "attempt",
	});
});

it("reads the messages behind a handover from any backend and drops what it can't", async () => {
	const load = {
		heldUpSeconds: 0,
		todayCompactionCount: 0,
		todayHeldUpSeconds: 0,
		untilMs: 0,
	};
	const read = async (messages: unknown) =>
		readAgentLoad(
			"remote-a",
			"agent",
			undefined,
			vi.fn().mockResolvedValue({
				...agentRuntimeBackendEnvelope(),
				routeAuthority: testDureBackendRouteAuthority(
					"dure-local",
					"backend-1",
					"remote-a",
				),
				result: { schemaVersion: 1, load: { ...load, messages } },
			}),
		);
	const unconfirmed = {
		count: 2,
		episode: "message-1",
		state: "other_conversation",
		text: "Run the tests.",
	};
	expect(await read({ waiting: 2, unconfirmed })).toEqual({
		...load,
		messages: { waiting: 2, unconfirmed },
	});
	// A newer backend's reason still says that nobody knows.
	expect(
		await read({ unconfirmed: { ...unconfirmed, state: "future" } }),
	).toEqual({
		...load,
		messages: { unconfirmed: { ...unconfirmed, state: "uncertain" } },
	});
	for (const nothing of [
		undefined,
		"future",
		{},
		{ waiting: 0 },
		{ waiting: -1, unconfirmed: { ...unconfirmed, text: 1 } },
	])
		expect(await read(nothing)).toEqual(load);
});

it("reads the backend digest without a compaction and ignores an empty count", async () => {
	const envelope = agentRuntimeBackendEnvelope();
	const dueAtMs = 1800000000000;
	for (const count of [2, 0]) {
		const digest = { count, dueAtMs };
		const invoke = vi.fn().mockResolvedValue({
			...envelope,
			result: { schemaVersion: 1, load: {
				heldUpSeconds: 0, todayHeldUpSeconds: 0, todayCompactionCount: 0, untilMs: 0, digest,
			} },
		});
		const load = await readAgentLoad(envelope.routeAuthority.profileId, "lead", undefined, invoke);
		expect(load?.digest).toEqual(count ? digest : undefined);
	}
});
