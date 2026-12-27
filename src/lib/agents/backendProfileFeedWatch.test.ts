import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
	BACKEND_FEED_STABLE_MS,
	backendFeedRetryDelayMs,
	installBackendProfileFeedWatch,
} from "@/lib/agents/backendProfileFeedWatch";
import { NO_PREVIOUS_BACKEND, usePreviousBackendStore } from "@/lib/platform/previousBackend";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

type FeedEvent = { kind: "changed" } | { kind: "error" };

let stop: (() => void) | undefined;

beforeEach(() => {
	vi.useFakeTimers();
	useStore.setState({ agents: [agentFixture()], projects: [] });
});

afterEach(() => {
	stop?.();
	stop = undefined;
	vi.useRealTimers();
	useStore.setState({ agents: [], projects: [] });
});

function flappingFeed() {
	let emit: ((event: FeedEvent) => void) | undefined;
	const subscribe = vi.fn(
		async (_profileId: string, onEvent: (event: FeedEvent) => void) => {
			emit = onEvent;
			return { close: async () => undefined };
		},
	);
	const opened = vi.fn();
	stop = installBackendProfileFeedWatch<FeedEvent>({
		profiles: () => new Set(["ssh-build"]),
		subscribe,
		apply: () => undefined,
		opened,
		withdraw: () => undefined,
	});
	return { subscribe, opened, drop: () => emit?.({ kind: "error" }) };
}

const flush = async () => {
	for (let index = 0; index < 5; index += 1) await Promise.resolve();
};

it("keeps backing off a feed that drops right after each open", async () => {
	const feed = flappingFeed();
	await flush();
	expect(feed.subscribe).toHaveBeenCalledTimes(1);

	for (let failures = 0; failures < 4; failures += 1) {
		feed.drop();
		const delay = backendFeedRetryDelayMs(failures);
		await vi.advanceTimersByTimeAsync(delay - 1);
		expect(feed.subscribe).toHaveBeenCalledTimes(failures + 1);
		await vi.advanceTimersByTimeAsync(1);
		expect(feed.subscribe).toHaveBeenCalledTimes(failures + 2);
	}
	// Four quick drops in a row: the next reopen waits 16 s, not 1 s.
	expect(backendFeedRetryDelayMs(4)).toBe(16_000);
});

it("forgives a feed's failures once it stayed open long enough", async () => {
	const feed = flappingFeed();
	await flush();
	feed.drop();
	await vi.advanceTimersByTimeAsync(backendFeedRetryDelayMs(0));
	feed.drop();
	await vi.advanceTimersByTimeAsync(backendFeedRetryDelayMs(1));
	expect(feed.subscribe).toHaveBeenCalledTimes(3);

	await vi.advanceTimersByTimeAsync(BACKEND_FEED_STABLE_MS);
	feed.drop();
	await vi.advanceTimersByTimeAsync(backendFeedRetryDelayMs(0));
	expect(feed.subscribe).toHaveBeenCalledTimes(4);
});

it("opens this computer's feed at once when its backend comes up, and a server's in its own time (#4418)", async () => {
	const tell = (start: "failed" | "up" | null) =>
		usePreviousBackendStore.setState({ shown: { ...NO_PREVIOUS_BACKEND, start } });
	tell("failed");
	const subscribe = vi.fn(async (_profileId: string) => {
		throw new Error("this computer's Dure backend has not started yet");
	});
	stop = installBackendProfileFeedWatch<FeedEvent>({
		profiles: () => new Set(["local", "ssh-build"]),
		subscribe,
		apply: () => undefined,
		withdraw: () => undefined,
	});
	// Up to the pause after the seventh failure, which is over a minute.
	for (let failures = 0; failures < 6; failures += 1) await vi.advanceTimersByTimeAsync(backendFeedRetryDelayMs(failures));
	subscribe.mockClear();
	tell("up");
	await flush();
	expect(subscribe.mock.calls.map(([profileId]) => profileId)).toEqual(["local"]);
	tell(null);
});
