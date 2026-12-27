import { afterEach, beforeEach, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
	attach: vi.fn(),
	detach: vi.fn(async (_observerId: string) => undefined),
}));

vi.mock("@/lib/ipc", () => ({
	hmux: { detachStructuredTerminal: mocks.detach },
}));
vi.mock("@/lib/terminal/structuredTerminalRecordAdapter", () => ({
	attachStructuredTerminalRecords: mocks.attach,
}));

import { HmuxStructuredTerminalAttachError } from "@/lib/hmux/failure/structuredTerminalAttachFailure";
import { watchReleasedTerminal } from "@/lib/terminal/releasedTerminalWatch";
import type { StructuredTerminalCarrierRecord } from "@/lib/terminal/structuredTerminalRecord";
import {
	hmuxStandaloneBinding,
	remoteHmuxStandaloneBinding,
} from "@/lib/terminal/terminalBinding";

const terminal = (body: unknown): StructuredTerminalCarrierRecord =>
	({
		kind: "terminal",
		decoded: { record: { terminalEpoch: "epoch-a", body } },
		encodedByteLength: 1,
	}) as never;
const frame = (throughEventId: bigint) =>
	terminal({ case: "viewportFrame", value: { throughEventId, title: "deploy" } });
const bell = (eventId: bigint) =>
	terminal({ case: "event", value: { eventId, event: { case: "bell", value: {} } } });
const adapter = (record: unknown): StructuredTerminalCarrierRecord =>
	({ kind: "adapter", record, encodedByteLength: 1 }) as never;

/** One attachment: its initial records, then what the test sends. */
function attachment(...initial: StructuredTerminalCarrierRecord[]) {
	const waiting: StructuredTerminalCarrierRecord[] = [];
	let deliver: ((record: StructuredTerminalCarrierRecord) => void) | undefined;
	return {
		terminalEpoch: "epoch-a",
		startDelivery: () => initial,
		readRecord: () =>
			new Promise<StructuredTerminalCarrierRecord>((resolve) => {
				const next = waiting.shift();
				if (next) resolve(next);
				else deliver = resolve;
			}),
		send(record: StructuredTerminalCarrierRecord) {
			const resolve = deliver;
			deliver = undefined;
			if (resolve) resolve(record);
			else waiting.push(record);
		},
	};
}

const binding = hmuxStandaloneBinding("session-a", "workspace-a");
let stop: (() => Promise<void>) | undefined;

function watch() {
	const seen = {
		onEvent: vi.fn(),
		onTitle: vi.fn(),
		onFact: vi.fn(),
		onExit: vi.fn(),
		onConnecting: vi.fn(),
	};
	stop = watchReleasedTerminal({
		surfaceId: "pane-surface",
		binding,
		sshHosts: () => [],
		...seen,
	});
	return seen;
}

const settle = () => vi.advanceTimersByTimeAsync(0);

beforeEach(() => {
	vi.useFakeTimers();
	vi.clearAllMocks();
});

afterEach(() => {
	void stop?.();
	stop = undefined;
	vi.useRealTimers();
});

it("reports each new event once, and none from before it connected", async () => {
	const session = attachment(frame(4n));
	mocks.attach.mockResolvedValue(session);
	const seen = watch();
	await settle();
	expect(mocks.attach).toHaveBeenCalledWith(
		expect.objectContaining({
			access: "alerts",
			binding,
			surfaceId: "pane-surface",
		}),
	);
	expect(seen.onTitle).toHaveBeenCalledWith("deploy");

	session.send(bell(4n));
	await settle();
	expect(seen.onEvent).not.toHaveBeenCalled();
	session.send(bell(5n));
	await settle();
	session.send(bell(5n));
	await settle();
	expect(seen.onEvent).toHaveBeenCalledOnce();
});

it("hands over the session's facts and its exit, and then ends", async () => {
	const session = attachment(frame(0n));
	mocks.attach.mockResolvedValue(session);
	const seen = watch();
	const fact = { kind: "working_directory", workingDirectory: { path: "/work" } };
	session.send(adapter(fact));
	session.send(
		adapter({ kind: "control", body: { kind: "exit", payload: { exit_code: 0 } } }),
	);
	await settle();
	expect(seen.onFact).toHaveBeenCalledWith(fact, "epoch-a");
	expect(seen.onExit).toHaveBeenCalledWith({ exitCode: 0, reason: undefined });
	expect(mocks.detach).toHaveBeenCalledOnce();
	await vi.advanceTimersByTimeAsync(120_000);
	expect(mocks.attach).toHaveBeenCalledOnce();
});

it("takes the last picture that comes with the exit, though an event is newer", async () => {
	const session = attachment(frame(4n));
	mocks.attach.mockResolvedValue(session);
	const seen = watch();
	session.send(bell(5n));
	session.send(frame(4n));
	session.send(adapter({ kind: "control", body: { kind: "exit" } }));
	await settle();
	expect(seen.onEvent).toHaveBeenCalledOnce();
	expect(seen.onExit).toHaveBeenCalledOnce();
});

it("connects again after a lost connection and goes on alerting", async () => {
	const lost = attachment(frame(0n));
	const next = attachment(frame(7n));
	mocks.attach.mockResolvedValueOnce(lost).mockResolvedValueOnce(next);
	const seen = watch();
	await settle();
	lost.send(adapter({ kind: "closed", code: "hmux_transport_interrupted" }));
	await settle();
	expect(mocks.attach).toHaveBeenCalledOnce();
	await vi.advanceTimersByTimeAsync(1_000);
	expect(mocks.attach).toHaveBeenCalledTimes(2);
	next.send(bell(8n));
	await settle();
	expect(seen.onEvent).toHaveBeenCalledOnce();
});

it("asks again while the pane's view still lets go of the terminal", async () => {
	mocks.attach
		.mockRejectedValueOnce(
			new HmuxStructuredTerminalAttachError({
				code: "hmux_structured_attach_conflict",
				message: "observer or surface is already attached",
				retryDirective: "retry_after_resync",
			}),
		)
		.mockResolvedValueOnce(attachment(frame(0n)));
	watch();
	await vi.advanceTimersByTimeAsync(1_000);
	expect(mocks.attach).toHaveBeenCalledTimes(2);
});

it("does not ask again for a session that is gone", async () => {
	mocks.attach.mockRejectedValue(
		new HmuxStructuredTerminalAttachError({
			code: "hmux_session_not_found",
			message: "gone",
			retryDirective: "never",
		}),
	);
	watch();
	await vi.advanceTimersByTimeAsync(120_000);
	expect(mocks.attach).toHaveBeenCalledOnce();
});

it("lets go of the connection when the pane shows its terminal again", async () => {
	const session = attachment(frame(0n));
	mocks.attach.mockImplementation(async ({ signal }: { signal: AbortSignal }) => ({
		...session,
		readRecord: () =>
			new Promise((_resolve, reject) =>
				signal.addEventListener("abort", () => reject(new Error("retired"))),
			),
	}));
	const seen = watch();
	await settle();
	let released = false;
	let letGo = () => {};
	mocks.detach.mockReturnValueOnce(
		new Promise((resolve) => {
			letGo = () => resolve(undefined);
		}),
	);
	void stop?.().then(() => {
		released = true;
	});
	await settle();
	expect(released).toBe(false);
	letGo();
	await settle();
	expect(released).toBe(true);
	await vi.advanceTimersByTimeAsync(120_000);
	expect(mocks.detach).toHaveBeenCalledOnce();
	expect(mocks.detach.mock.calls[0]?.[0]).toBe(
		mocks.attach.mock.calls[0]?.[0].observerId,
	);
	expect(mocks.attach).toHaveBeenCalledOnce();
	expect(seen.onEvent).not.toHaveBeenCalled();
});

it("connects a few terminals at a time", async () => {
	const answers: ((session: unknown) => void)[] = [];
	mocks.attach.mockImplementation(
		() => new Promise((resolve) => answers.push(resolve)),
	);
	const stops = Array.from({ length: 6 }, () => {
		watch();
		return stop;
	});
	await settle();
	expect(mocks.attach).toHaveBeenCalledTimes(4);
	// A server that doesn't answer holds up only its own terminals.
	const elsewhere = watchReleasedTerminal({
		surfaceId: "server-surface",
		binding: remoteHmuxStandaloneBinding("session-b", "workspace-b", "server", "nonce"),
		sshHosts: () => [],
		onEvent: vi.fn(),
		onTitle: vi.fn(),
		onFact: vi.fn(),
		onExit: vi.fn(),
		onConnecting: vi.fn(),
	});
	await settle();
	expect(mocks.attach).toHaveBeenCalledTimes(5);
	void elsewhere();
	answers[0](attachment(frame(0n)));
	await settle();
	expect(mocks.attach).toHaveBeenCalledTimes(6);
	for (const each of stops) void each?.();
	for (const answer of answers) answer(attachment(frame(0n)));
	await settle();
	for (const answer of answers) answer(attachment(frame(0n)));
	await settle();
});
