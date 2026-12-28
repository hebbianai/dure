import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stopFenceFixture } from "@/test/agentFixtures";
import { terminalInputLatency } from "@/lib/terminal/interaction/terminalInputLatency";
import {
	hmuxLocalBinding,
	hmuxManagedBinding,
	hmuxStandaloneBinding,
	remoteHmuxManagedBinding,
	remoteHmuxStandaloneBinding,
} from "@/lib/terminal/terminalBinding";
import {
	bellEventRecord as bellEventRecordFixture,
	viewportFrameRecord as frameRecordFixture,
	viewportFramePartRecords,
} from "@/test/terminalRecordFixtures";
import type { SshHostConfig } from "@/types";

const mocks = vi.hoisted(() => ({
	attachLocal: vi.fn(),
	detach: vi.fn().mockResolvedValue(undefined),
	attachRemote: vi.fn(),
	resolveRemote: vi.fn(),
	pullRecords: new Map<string, ArrayBuffer[]>(),
	pullRequestCounts: new Map<string, number>(),
	pullWaiters: new Map<
		string,
		Array<{
			resolve(record: ArrayBuffer): void;
			reject(cause: unknown): void;
		}>
	>(),
}));

vi.mock("@/lib/ipc", () => ({
	hmux: {
		detachStructuredTerminal: mocks.detach,
		attachStructuredTerminal: (request: { observerId: string }) =>
			adaptPulledAttach(mocks.attachLocal, request),
		attachRemoteStructuredTerminal: (request: { observerId: string }) =>
			adaptPulledAttach(mocks.attachRemote, request),
		nextStructuredTerminalRecord: (observerId: string) =>
			nextPulledRecord(observerId),
	},
}));

async function adaptPulledAttach(
	attach: typeof mocks.attachLocal,
	request: { observerId: string },
) {
	let deliveredBeforeReceipt = 0;
	let receiptResolved = false;
	const receipt = await attach({
		...request,
		onRecord: (record: ArrayBuffer) => {
			if (!receiptResolved) deliveredBeforeReceipt += 1;
			deliverPulledRecord(request.observerId, record);
		},
	});
	receiptResolved = true;
	return {
		...receipt,
		initialDeliveryRecordCount: Math.max(
			receipt.initialDeliveryRecordCount ?? 0,
			deliveredBeforeReceipt,
		),
	};
}

function deliverPulledRecord(observerId: string, record: ArrayBuffer): void {
	const waiter = mocks.pullWaiters.get(observerId)?.shift();
	if (waiter) {
		waiter.resolve(record);
		return;
	}
	const queued = mocks.pullRecords.get(observerId) ?? [];
	queued.push(record);
	mocks.pullRecords.set(observerId, queued);
}

function nextPulledRecord(observerId: string): Promise<ArrayBuffer> {
	mocks.pullRequestCounts.set(
		observerId,
		(mocks.pullRequestCounts.get(observerId) ?? 0) + 1,
	);
	const record = mocks.pullRecords.get(observerId)?.shift();
	if (record) return Promise.resolve(record);
	return new Promise((resolve, reject) => {
		const waiters = mocks.pullWaiters.get(observerId) ?? [];
		waiters.push({ resolve, reject });
		mocks.pullWaiters.set(observerId, waiters);
	});
}

vi.mock("@/lib/hmux/remote/remoteHmuxControllerResolution", () => ({
	resolveRemoteHmuxStandaloneController: mocks.resolveRemote,
}));

import {
	attachStructuredTerminalRecords as attachStructuredTerminalRecordsWithAccess,
	StructuredTerminalAttachInitialFrameError,
	structuredTerminalPaneAccess,
	type StructuredTerminalRecordAttachRequest,
} from "@/lib/terminal/structuredTerminalRecordAdapter";

const attachStructuredTerminalRecords = (
	request: Omit<StructuredTerminalRecordAttachRequest, "access">,
) =>
	attachStructuredTerminalRecordsWithAccess({
		...request,
		access: "writer",
	});

const receipt = {
	terminalEpoch: "terminal-1",
	throughOutputSeq: "1",
	stateRevision: "1",
	initialDeliveryRecordCount: 0,
	selectedCapabilities: [],
};

const TEST_EPOCH = "terminal-1";

function viewportFrameRecord(
	revision: bigint,
	throughEventId = 0n,
	columns = 1,
): Uint8Array {
	return frameRecordFixture({
		terminalEpoch: TEST_EPOCH,
		projectionRevision: revision,
		damageBaseProjectionRevision: revision - 1n,
		throughEventId,
		columns,
		texts: ["x".repeat(columns)],
	});
}

function multipartViewportFrameRecords(
	revision: bigint,
	throughEventId: bigint,
): readonly Uint8Array[] {
	return viewportFramePartRecords(
		viewportFrameRecord(revision, throughEventId),
	);
}

function bellEventRecord(eventId: bigint, revision: bigint): Uint8Array {
	return bellEventRecordFixture(eventId, revision, TEST_EPOCH);
}

describe("structured terminal record carrier", () => {
	afterEach(() => {
		vi.unstubAllEnvs();
		vi.restoreAllMocks();
		terminalInputLatency.resetMeasurements();
	});

	beforeEach(() => {
		for (const waiters of mocks.pullWaiters.values()) {
			for (const waiter of waiters) waiter.reject(new Error("test reset"));
		}
		mocks.pullRecords.clear();
		mocks.pullRequestCounts.clear();
		mocks.pullWaiters.clear();
		mocks.detach.mockReset().mockResolvedValue(undefined);
		mocks.attachLocal.mockReset().mockResolvedValue(receipt);
		mocks.attachRemote.mockReset().mockResolvedValue(receipt);
		mocks.resolveRemote.mockReset();
	});

	it("measures a sampled multipart delivery only in the perf build", async () => {
		vi.stubEnv("MODE", "perf");
		const attached = await attachStructuredTerminalRecords({
			observerId: "observer-a",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
		});
		attached.startDelivery();
		// The long pull can already be pending when the user starts typing.
		const pending = attached.readRecord();
		terminalInputLatency.noteInput("surface-a");
		const sample = terminalInputLatency.beginInput({ terminalId: "surface-a" });
		const parts = multipartViewportFrameRecords(1n, 0n);
		for (const part of parts) {
			deliverPulledRecord("observer-a", part.buffer as ArrayBuffer);
		}
		const delivered = await pending;
		expect(delivered.kind).toBe("terminal");
		expect(delivered).toMatchObject({
			deliveryTiming: {
				sampleSequence: sample?.sequence,
				partCount: parts.length,
				encodedBytes: parts.reduce((sum, part) => sum + part.byteLength, 0),
				firstCarrierResolvedAt: expect.any(Number),
				lastCarrierResolvedAt: expect.any(Number),
				decodedAt: expect.any(Number),
				decodeWorkMs: expect.any(Number),
			},
		});
	});

	it.each(["production", "development"])("does not read a diagnostic clock in %s", async (mode) => {
		vi.stubEnv("MODE", mode);
		const attached = await attachStructuredTerminalRecords({
			observerId: "observer-a",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
		});
		attached.startDelivery();
		terminalInputLatency.noteInput("surface-a");
		terminalInputLatency.beginInput({ terminalId: "surface-a" });
		const clock = vi.spyOn(performance, "now");
		const pending = attached.readRecord();
		deliverPulledRecord("observer-a", viewportFrameRecord(1n).buffer as ArrayBuffer);
		const delivered = await pending;
		expect(delivered.kind).toBe("terminal");
		expect(delivered).not.toHaveProperty("deliveryTiming");
		expect(clock).not.toHaveBeenCalled();
	});

	it("uses the local typed surface without constructing a legacy transport", async () => {
		const binding = hmuxStandaloneBinding("session-a", "workspace-a");

		await attachStructuredTerminalRecords({
			observerId: "observer-a",
			surfaceId: "surface-a",
			binding,
			sshHosts: [],
		});

		expect(mocks.attachLocal).toHaveBeenCalledOnce();
		expect(mocks.attachRemote).not.toHaveBeenCalled();
	});

	it("rejects terminal-inferred runtime state at the adapter boundary", async () => {
		mocks.attachLocal.mockImplementation(
			(request: { onRecord(record: ArrayBuffer): void }) => {
				const state = new TextEncoder().encode(
					JSON.stringify({
						kind: "agent_runtime_state",
						state: {
							terminalEpoch: "terminal-1",
							revision: "7",
							observedThroughOutputSeq: "1",
							lifecycle: "running",
							activity: "waiting",
							attention: "none",
							source: "terminal_inference",
							turnCompletedCount: "0",
						},
					}),
				);
				request.onRecord(state.buffer as ArrayBuffer);
				return Promise.resolve({ ...receipt, initialDeliveryRecordCount: 1 });
			},
		);

		const attached = await attachStructuredTerminalRecords({
			observerId: "observer-a",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
		});

		expect(attached.startDelivery()).toEqual([
			{
				kind: "failure",
				reason: "structured terminal adapter sent an invalid control record",
				encodedByteLength: 0,
			},
		]);
	});

	it("keeps a program's valid status and drops a malformed one without rejecting Host state", async () => {
		const runtimeState = (revision: string, programStatus: unknown) =>
			new TextEncoder().encode(
				JSON.stringify({
					kind: "agent_runtime_state",
					state: {
						terminalEpoch: "terminal-1",
						revision,
						observedThroughOutputSeq: "1",
						lifecycle: "running",
						activity: "waiting",
						attention: "none",
						source: "process_lifecycle",
						turnCompletedCount: "0",
						programStatus,
					},
				}),
			);
		mocks.attachLocal.mockImplementation(
			(request: { onRecord(record: ArrayBuffer): void }) => {
				for (const record of [
					runtimeState("7", {
						state: "blocked",
						blocked_kind: "permission",
						app: "claude-code",
						message: "Allow Bash(cargo test)?",
					}),
					runtimeState("8", { state: "done", blocked_kind: "auth" }),
				]) {
					request.onRecord(record.buffer as ArrayBuffer);
				}
				return Promise.resolve({ ...receipt, initialDeliveryRecordCount: 2 });
			},
		);

		const attached = await attachStructuredTerminalRecords({
			observerId: "observer-a",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
		});

		const delivered = attached.startDelivery();
		expect(delivered).toMatchObject([
			{
				kind: "adapter",
				record: {
					kind: "agent_runtime_state",
					state: {
						revision: "7",
						programStatus: {
							state: "blocked",
							blocked_kind: "permission",
							app: "claude-code",
							message: "Allow Bash(cargo test)?",
						},
					},
				},
			},
			{
				kind: "adapter",
				record: { kind: "agent_runtime_state", state: { revision: "8" } },
			},
		]);
		const malformed = delivered[1];
		expect(
			malformed.kind === "adapter" &&
				malformed.record.kind === "agent_runtime_state" &&
				"programStatus" in malformed.record.state,
		).toBe(false);
	});

	it("reads an absent attention id as either null or omitted", async () => {
		// Every desktop adapter (src-tauri hmux/wire) sends the explicit null;
		// the omitted shape is what Windows builds before it sent.
		const runtimeState = (revision: string, attentionId?: null) =>
			new TextEncoder().encode(
				JSON.stringify({
					kind: "agent_runtime_state",
					state: {
						terminalEpoch: "terminal-1",
						revision,
						observedThroughOutputSeq: "1",
						lifecycle: "running",
						activity: "waiting",
						attention: "none",
						...(attentionId === undefined ? {} : { attentionId }),
						source: "provider_event",
						turnCompletedCount: "0",
					},
				}),
			);
		mocks.attachLocal.mockImplementation(
			(request: { onRecord(record: ArrayBuffer): void }) => {
				for (const record of [runtimeState("7", null), runtimeState("8")]) {
					request.onRecord(record.buffer as ArrayBuffer);
				}
				return Promise.resolve({ ...receipt, initialDeliveryRecordCount: 2 });
			},
		);

		const attached = await attachStructuredTerminalRecords({
			observerId: "observer-a",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
		});

		const states = attached
			.startDelivery()
			.map((delivered) =>
				delivered.kind === "adapter" &&
				delivered.record.kind === "agent_runtime_state"
					? delivered.record.state
					: undefined,
			);
		expect(states.map((state) => state?.revision)).toEqual(["7", "8"]);
		expect(states.every((state) => state && !("attentionId" in state))).toBe(
			true,
		);
	});

	it("carries the Host's background work fact only beside working activity", async () => {
		const runtimeState = (
			revision: string,
			activity: string,
			backgroundWork: unknown,
			scheduledOnly?: unknown,
		) =>
			new TextEncoder().encode(
				JSON.stringify({
					kind: "agent_runtime_state",
					state: {
						terminalEpoch: "terminal-1",
						revision,
						observedThroughOutputSeq: "1",
						lifecycle: "running",
						activity,
						attention: "none",
						source: "provider_event",
						turnCompletedCount: "0",
						backgroundWork,
						scheduledOnly,
					},
				}),
			);
		mocks.attachLocal.mockImplementation(
			(request: { onRecord(record: ArrayBuffer): void }) => {
				for (const record of [
					runtimeState("7", "working", true),
					runtimeState("8", "waiting", true),
					runtimeState("9", "working", "yes"),
					runtimeState("10", "working", true, true),
					runtimeState("11", "waiting", true, true),
				]) {
					request.onRecord(record.buffer as ArrayBuffer);
				}
				return Promise.resolve({ ...receipt, initialDeliveryRecordCount: 5 });
			},
		);

		const attached = await attachStructuredTerminalRecords({
			observerId: "observer-a",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
		});

		const states = attached
			.startDelivery()
			.map((delivered) =>
				delivered.kind === "adapter" &&
				delivered.record.kind === "agent_runtime_state"
					? delivered.record.state
					: undefined,
			);
		expect(states.map((state) => state?.revision)).toEqual([
			"7",
			"8",
			"9",
			"10",
			"11",
		]);
		expect(
			states.map((state) => [state?.backgroundWork, state?.scheduledOnly]),
		).toEqual([
			[true, undefined],
			[undefined, undefined],
			[undefined, undefined],
			[true, true],
			[undefined, undefined],
		]);
	});

	it("carries the prompts unsent input holds and drops a malformed count without rejecting Host state", async () => {
		const runtimeState = (
			revision: string,
			lifecycle: string,
			heldPrompts: unknown,
		) =>
			new TextEncoder().encode(
				JSON.stringify({
					kind: "agent_runtime_state",
					state: {
						terminalEpoch: "terminal-1",
						revision,
						observedThroughOutputSeq: "1",
						lifecycle,
						activity: "waiting",
						attention: "none",
						source: "provider_event",
						turnCompletedCount: "0",
						heldPrompts,
					},
				}),
			);
		const held = { count: 3, sinceUnixMs: 1_700_000_000_000 };
		mocks.attachLocal.mockImplementation(
			(request: { onRecord(record: ArrayBuffer): void }) => {
				for (const record of [
					runtimeState("7", "running", held),
					runtimeState("8", "running", { count: 0, sinceUnixMs: 1 }),
					runtimeState("9", "running", { count: "3", sinceUnixMs: 1 }),
					runtimeState("10", "exited", held),
				]) {
					request.onRecord(record.buffer as ArrayBuffer);
				}
				return Promise.resolve({ ...receipt, initialDeliveryRecordCount: 4 });
			},
		);

		const attached = await attachStructuredTerminalRecords({
			observerId: "observer-a",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
		});

		const states = attached
			.startDelivery()
			.map((delivered) =>
				delivered.kind === "adapter" &&
				delivered.record.kind === "agent_runtime_state"
					? delivered.record.state
					: undefined,
			);
		expect(states.map((state) => state?.revision)).toEqual(["7", "8", "9", "10"]);
		expect(states.map((state) => state?.heldPrompts)).toEqual([
			held,
			undefined,
			undefined,
			undefined,
		]);
	});

	it("carries the unsent text beside the state, only while it holds messages", async () => {
		const runtimeState = (
			revision: string,
			heldPrompts: unknown,
			heldDraft: unknown,
		) =>
			new TextEncoder().encode(
				JSON.stringify({
					kind: "agent_runtime_state",
					state: {
						terminalEpoch: "terminal-1",
						revision,
						observedThroughOutputSeq: "1",
						lifecycle: "running",
						activity: "waiting",
						attention: "none",
						source: "provider_event",
						turnCompletedCount: "0",
						heldPrompts,
					},
					heldDraft,
				}),
			);
		const held = { count: 6, sinceUnixMs: 1_700_000_000_000 };
		const draft = { revision: "12", preview: "fix the flaky test" };
		mocks.attachLocal.mockImplementation(
			(request: { onRecord(record: ArrayBuffer): void }) => {
				for (const record of [
					runtimeState("7", held, draft),
					runtimeState("8", undefined, draft),
					runtimeState("9", held, { revision: "0", preview: "x" }),
					runtimeState("10", held, { revision: "12", preview: "" }),
					runtimeState("11", held, {
						revision: "12",
						preview: "x".repeat(202),
					}),
					runtimeState("12", held, { revision: 12, preview: "x" }),
				]) {
					request.onRecord(record.buffer as ArrayBuffer);
				}
				return Promise.resolve({ ...receipt, initialDeliveryRecordCount: 6 });
			},
		);

		const attached = await attachStructuredTerminalRecords({
			observerId: "observer-a",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
		});

		const records = attached
			.startDelivery()
			.map((delivered) =>
				delivered.kind === "adapter" &&
				delivered.record.kind === "agent_runtime_state"
					? delivered.record
					: undefined,
			);
		expect(records.map((record) => record?.state.revision)).toEqual([
			"7",
			"8",
			"9",
			"10",
			"11",
			"12",
		]);
		expect(records.map((record) => record?.heldDraft)).toEqual([
			{ revision: 12n, preview: "fix the flaky test" },
			undefined,
			undefined,
			undefined,
			undefined,
			undefined,
		]);
		expect(
			JSON.stringify(records[0]?.state, (_key, value) =>
				typeof value === "bigint" ? value.toString() : value,
			),
			"the state the store keeps never carries the text",
		).not.toContain("flaky");
	});

	it("carries the Host's own input reasons only beside input it waits on", async () => {
		const held = { count: 5, sinceUnixMs: 1_700_000_000_000 };
		const runtimeState = (
			revision: string,
			attention: string,
			inputReason: unknown,
			heldPrompts?: unknown,
		) =>
			new TextEncoder().encode(
				JSON.stringify({
					kind: "agent_runtime_state",
					state: {
						terminalEpoch: "terminal-1",
						revision,
						observedThroughOutputSeq: "1",
						lifecycle: "running",
						activity: "waiting",
						attention,
						...(attention === "none" ? {} : { attentionId: `attention-${revision}` }),
						source: "provider_event",
						turnCompletedCount: "0",
						inputReason,
						heldPrompts,
					},
				}),
			);
		mocks.attachLocal.mockImplementation(
			(request: { onRecord(record: ArrayBuffer): void }) => {
				for (const record of [
					runtimeState("7", "input_required", "terminal_dialog"),
					runtimeState("8", "input_required", "signed_out"),
					runtimeState("9", "approval_required", "terminal_dialog"),
					runtimeState("10", "none", "terminal_dialog"),
					runtimeState("11", "input_required", "held_prompts", held),
					runtimeState("12", "input_required", "held_prompts", { count: 0 }),
				]) {
					request.onRecord(record.buffer as ArrayBuffer);
				}
				return Promise.resolve({ ...receipt, initialDeliveryRecordCount: 6 });
			},
		);

		const attached = await attachStructuredTerminalRecords({
			observerId: "observer-a",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
		});

		const states = attached
			.startDelivery()
			.map((delivered) =>
				delivered.kind === "adapter" &&
				delivered.record.kind === "agent_runtime_state"
					? delivered.record.state
					: undefined,
			);
		expect(states.map((state) => state?.revision)).toEqual([
			"7",
			"8",
			"9",
			"10",
			"11",
			"12",
		]);
		expect(states.map((state) => state?.inputReason)).toEqual([
			"terminal_dialog",
			undefined,
			undefined,
			undefined,
			"held_prompts",
			// The held-prompts wait rides only beside the prompts it counts.
			undefined,
		]);
	});

	it("carries what a question asks only beside the question it waits on", async () => {
		const questionRequest = {
			questions: [
				{
					header: "Database",
					question: "Which database?",
					options: [{ label: "SQLite", description: "One file" }],
					otherAnswer: true,
				},
			],
		};
		const runtimeState = (revision: string, fields: Record<string, unknown>) =>
			new TextEncoder().encode(
				JSON.stringify({
					kind: "agent_runtime_state",
					state: {
						terminalEpoch: "terminal-1",
						revision,
						observedThroughOutputSeq: "1",
						lifecycle: "running",
						activity: "waiting",
						attention: "input_required",
						attentionId: `attention-${revision}`,
						source: "provider_event",
						turnCompletedCount: "0",
						questionRequest,
						...fields,
					},
				}),
			);
		mocks.attachLocal.mockImplementation(
			(request: { onRecord(record: ArrayBuffer): void }) => {
				for (const record of [
					runtimeState("7", {}),
					runtimeState("8", { attention: "approval_required" }),
					runtimeState("9", { startupGate: "login" }),
					runtimeState("10", { questionRequest: { questions: "Which?" } }),
					runtimeState("11", { attention: "error", turnFailure: "rate_limit" }),
				]) {
					request.onRecord(record.buffer as ArrayBuffer);
				}
				return Promise.resolve({ ...receipt, initialDeliveryRecordCount: 5 });
			},
		);

		const attached = await attachStructuredTerminalRecords({
			observerId: "observer-a",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
		});

		const states = attached
			.startDelivery()
			.map((delivered) =>
				delivered.kind === "adapter" &&
				delivered.record.kind === "agent_runtime_state"
					? delivered.record.state
					: undefined,
			);
		expect(states.map((state) => state?.revision)).toEqual(["7", "8", "9", "10", "11"]);
		expect(states[states.length - 1]?.turnFailure).toBe("rate_limit");
		expect(states.map((state) => state?.questionRequest)).toEqual([
			questionRequest,
			undefined,
			undefined,
			// A malformed one is a plain question, answered in the terminal.
			undefined,
			undefined,
		]);
	});

	it("carries generic agent identity transitions in the ordered pull stream", async () => {
		mocks.attachLocal.mockImplementation(
			(request: { onRecord(record: ArrayBuffer): void }) => {
				const identity = new TextEncoder().encode(
					JSON.stringify({
						kind: "agent_identity",
						identity: {
							terminalEpoch: "terminal-1",
							observedThroughOutputSeq: "1",
							agent: "codex",
							source: "process_inspection",
						},
					}),
				);
				request.onRecord(identity.buffer as ArrayBuffer);
				return Promise.resolve({ ...receipt, initialDeliveryRecordCount: 1 });
			},
		);

		const attached = await attachStructuredTerminalRecords({
			observerId: "observer-a",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
		});

		expect(attached.startDelivery()).toMatchObject([
			{
				kind: "adapter",
				record: {
					kind: "agent_identity",
					identity: { agent: "codex", source: "process_inspection" },
				},
			},
		]);
	});

	it.each([
		["/Users/dev/project", "process_inspection", "/Users/dev/project"],
		// Linux names a process's removed folder this way (proc_pid_cwd(5)).
		["/home/dev/task (deleted)", "process_inspection", "/home/dev/task"],
		["/home/dev/task (deleted)", "launch_fallback", "/home/dev/task (deleted)"],
	])("carries the working directory %s (%s) in the ordered pull stream", async (reported, source, path) => {
		mocks.attachLocal.mockImplementation(
			(request: { onRecord(record: ArrayBuffer): void }) => {
				const workingDirectory = new TextEncoder().encode(
					JSON.stringify({
						kind: "working_directory",
						workingDirectory: {
							terminalEpoch: "terminal-1",
							observedThroughOutputSeq: "1",
							path: reported,
							source,
						},
					}),
				);
				request.onRecord(workingDirectory.buffer as ArrayBuffer);
				return Promise.resolve({ ...receipt, initialDeliveryRecordCount: 1 });
			},
		);

		const attached = await attachStructuredTerminalRecords({
			observerId: "observer-a",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
		});

		expect(attached.startDelivery()).toMatchObject([
			{
				kind: "adapter",
				record: {
					kind: "working_directory",
					workingDirectory: { path, source },
				},
			},
		]);
	});

	it("releases the decoded initial frame while the live attachment remains", async () => {
		mocks.attachLocal.mockImplementation(
			(request: { onRecord(record: ArrayBuffer): void }) => {
				const seed = viewportFrameRecord(1n, 0n, 512);
				request.onRecord(seed.buffer as ArrayBuffer);
				return Promise.resolve({ ...receipt, initialDeliveryRecordCount: 1 });
			},
		);
		const attachment = await attachStructuredTerminalRecords({
			observerId: "observer-release-seed",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
		});
		const WeakReference = (
			globalThis as typeof globalThis & {
				WeakRef: new <T extends object>(
					target: T,
				) => {
					deref(): T | undefined;
				};
			}
		).WeakRef;
		const weak = (() => {
			const record = attachment.startDelivery()[0];
			if (!record) throw new Error("initial frame is missing");
			return new WeakReference(record);
		})();
		const [{ setFlagsFromString }, { runInNewContext }] = await Promise.all([
			import("node:v8"),
			import("node:vm"),
		]);
		setFlagsFromString("--expose_gc");
		const collect = runInNewContext("gc") as () => void;
		for (let attempt = 0; attempt < 20 && weak.deref(); attempt += 1) {
			await new Promise((resolve) => setTimeout(resolve, 0));
			collect();
		}

		expect(weak.deref()).toBeUndefined();
		expect(attachment.startDelivery()).toEqual([]);
	});

	it("keeps exactly one raw pull active across a multipart frame", async () => {
		const attachment = await attachStructuredTerminalRecords({
			observerId: "observer-a",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
		});
		attachment.startDelivery();
		const reading = attachment.readRecord();
		expect(mocks.pullRequestCounts.get("observer-a")).toBe(1);
		expect(mocks.pullWaiters.get("observer-a")).toHaveLength(1);

		const parts = multipartViewportFrameRecords(2n, 1n);
		deliverPulledRecord("observer-a", parts[0].buffer as ArrayBuffer);
		await vi.waitFor(() =>
			expect(mocks.pullRequestCounts.get("observer-a")).toBe(2),
		);
		expect(mocks.pullWaiters.get("observer-a")).toHaveLength(1);
		deliverPulledRecord("observer-a", parts[1].buffer as ArrayBuffer);

		const record = await reading;
		expect(record.kind).toBe("terminal");
		expect(mocks.pullRequestCounts.get("observer-a")).toBe(2);
	});

	it.each(["hidden", "writer"] as const)(
		"requires a retained %s viewport to supply its first frame",
		async (access) => {
			mocks.attachLocal.mockResolvedValueOnce({
				...receipt,
				selectedCapabilities:
					access === "hidden"
						? ["terminal_viewport_projection_v1"]
						: ["agent_runtime_state_only_v1"],
			});
			const attached = await attachStructuredTerminalRecordsWithAccess({
				access,
				observerId: "observer-without-viewport",
				surfaceId: "surface-a",
				binding: hmuxManagedBinding("session-a", "workspace-a"),
				sshHosts: [],
				requireInitialViewportFrame: true,
			});
			expect(() => attached.startDelivery()).toThrow(
				StructuredTerminalAttachInitialFrameError,
			);
		},
	);

	it.each([
		hmuxLocalBinding("observed", "workspace-a"),
		hmuxManagedBinding("shell", "dure-local-shells-v1"),
		remoteHmuxStandaloneBinding("remote", "workspace-a", "server", "nonce"),
	])("keeps shell alerts for a hidden $runtime pane", (binding) => {
		expect(structuredTerminalPaneAccess(binding, "hidden")).toBe("alerts");
		expect(structuredTerminalPaneAccess(binding, "writer")).toBe("writer");
	});

	it("enforces the Host receipt's complete initial-frame contract for retained recovery", async () => {
		mocks.attachLocal.mockResolvedValueOnce({
			...receipt,
			initialDeliveryRecordCount: 0,
		});
		const withoutSeed = await attachStructuredTerminalRecords({
			observerId: "observer-missing-seed",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
			requireInitialViewportFrame: true,
		});

		expect(() => withoutSeed.startDelivery()).toThrow(
			StructuredTerminalAttachInitialFrameError,
		);

		mocks.attachLocal.mockImplementationOnce(
			(request: { onRecord(record: ArrayBuffer): void }) => {
				const seed = viewportFrameRecord(1n);
				request.onRecord(seed.buffer as ArrayBuffer);
				return Promise.resolve({ ...receipt, initialDeliveryRecordCount: 1 });
			},
		);
		const withSeed = await attachStructuredTerminalRecords({
			observerId: "observer-with-seed",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
			requireInitialViewportFrame: true,
		});

		expect(withSeed.startDelivery()).toHaveLength(1);
	});

	it("waits across invoke resolution for the counted large initial seed callback", async () => {
		let deliverFromCarrier!: (record: ArrayBuffer) => void;
		mocks.attachLocal.mockImplementation(
			(request: { onRecord(record: ArrayBuffer): void }) => {
				deliverFromCarrier = request.onRecord;
				return Promise.resolve({
					...receipt,
					initialDeliveryRecordCount: 1,
				});
			},
		);
		const attaching = attachStructuredTerminalRecords({
			observerId: "observer-delayed-seed",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
			requireInitialViewportFrame: true,
		});
		let settled = false;
		void attaching.then(() => {
			settled = true;
		});
		await vi.waitFor(() => expect(deliverFromCarrier).toBeTypeOf("function"));
		await Promise.resolve();
		expect(settled).toBe(false);

		const seed = viewportFrameRecord(1n, 0n, 512);
		expect(seed.byteLength).toBeGreaterThan(1_024);
		deliverFromCarrier(seed.buffer as ArrayBuffer);

		const attachment = await attaching;
		expect(attachment.startDelivery()).toHaveLength(1);
	});

	it("preserves a counted pre-receipt close over the generic missing-seed failure", async () => {
		mocks.attachLocal.mockImplementation(
			(request: { onRecord(record: ArrayBuffer): void }) => {
				const closed = new TextEncoder().encode(
					JSON.stringify({
						kind: "closed",
						code: "hmux_attach_stream_closed",
						message: "exact initial stream close",
						retryDirective: "never",
					}),
				);
				request.onRecord(closed.buffer as ArrayBuffer);
				return Promise.resolve({
					...receipt,
					initialDeliveryRecordCount: 1,
				});
			},
		);

		const attachment = await attachStructuredTerminalRecords({
			observerId: "observer-closed-before-seed",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
			requireInitialViewportFrame: true,
		});

		expect(attachment.startDelivery()).toMatchObject([
			{
				kind: "adapter",
				record: {
					kind: "closed",
					code: "hmux_attach_stream_closed",
					message: "exact initial stream close",
				},
			},
		]);
	});

	it("preserves counted pre-receipt protocol and control failures", async () => {
		for (const [index, fixture] of [
			{
				record: new TextEncoder().encode("invalid adapter control"),
				expected: /structured terminal adapter sent an invalid control record/,
			},
			{
				record: new TextEncoder().encode(
					JSON.stringify({
						kind: "control",
						body: {
							kind: "error",
							message: "exact initial Host control error",
						},
					}),
				),
				expected: null,
			},
		].entries()) {
			mocks.attachLocal.mockImplementationOnce(
				(request: { onRecord(record: ArrayBuffer): void }) => {
					request.onRecord(fixture.record.buffer as ArrayBuffer);
					return Promise.resolve({
						...receipt,
						initialDeliveryRecordCount: 1,
					});
				},
			);
			const attachment = await attachStructuredTerminalRecords({
				observerId: `observer-initial-failure-${index}`,
				surfaceId: "surface-a",
				binding: hmuxStandaloneBinding("session-a", "workspace-a"),
				sshHosts: [],
				requireInitialViewportFrame: true,
			});
			if (fixture.expected) {
				expect(attachment.startDelivery()).toMatchObject([
					{
						kind: "failure",
						reason: expect.stringMatching(fixture.expected),
					},
				]);
			} else {
				expect(attachment.startDelivery()).toMatchObject([
					{
						kind: "adapter",
						record: {
							kind: "control",
							body: {
								kind: "error",
								message: "exact initial Host control error",
							},
						},
					},
				]);
			}
		}
	});

	it("retires a delayed counted seed without publishing into its successor", async () => {
		let deliverFromCarrier!: (record: ArrayBuffer) => void;
		let current = true;
		mocks.attachLocal.mockImplementation(
			(request: { onRecord(record: ArrayBuffer): void }) => {
				deliverFromCarrier = request.onRecord;
				return Promise.resolve({
					...receipt,
					initialDeliveryRecordCount: 1,
				});
			},
		);
		const attaching = attachStructuredTerminalRecords({
			observerId: "observer-retired-delayed-seed",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
			requireInitialViewportFrame: true,
			isCurrent: () => current,
		});
		await vi.waitFor(() => expect(deliverFromCarrier).toBeTypeOf("function"));
		current = false;
		const seed = viewportFrameRecord(1n);
		deliverFromCarrier(seed.buffer as ArrayBuffer);

		await expect(attaching).rejects.toThrow(
			"structured_terminal_attach_retired",
		);
	});

	it("aborts a counted seed wait without waiting for the missing callback", async () => {
		const controller = new AbortController();
		mocks.attachLocal.mockResolvedValueOnce({
			...receipt,
			initialDeliveryRecordCount: 1,
		});
		const attaching = attachStructuredTerminalRecords({
			observerId: "observer-aborted-missing-seed",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
			requireInitialViewportFrame: true,
			signal: controller.signal,
		});
		await vi.waitFor(() => expect(mocks.attachLocal).toHaveBeenCalledOnce());

		controller.abort();

		await expect(attaching).rejects.toThrow(
			"structured_terminal_attach_retired",
		);
	});

	it("preserves side-record order around one contiguous multipart frame", async () => {
		let deliverFromCarrier!: (record: ArrayBuffer) => void;
		let resolveAttach!: (value: typeof receipt) => void;
		mocks.attachLocal.mockImplementation(
			(request: { onRecord(record: ArrayBuffer): void }) =>
				new Promise<typeof receipt>((resolve) => {
					deliverFromCarrier = request.onRecord;
					resolveAttach = resolve;
				}),
		);
		const attaching = attachStructuredTerminalRecords({
			observerId: "observer-a",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
		});
		await vi.waitFor(() => expect(deliverFromCarrier).toBeTypeOf("function"));
		const first = viewportFrameRecord(1n);
		const before = bellEventRecord(1n, 1n);
		const multipart = multipartViewportFrameRecords(2n, 1n);
		const after = bellEventRecord(2n, 2n);
		const control = new TextEncoder().encode(
			JSON.stringify({ kind: "control", body: { kind: "exit" } }),
		);
		for (const record of [first, before, ...multipart, after, control]) {
			deliverFromCarrier(record.buffer as ArrayBuffer);
		}

		resolveAttach({ ...receipt, initialDeliveryRecordCount: 6 });
		const attachment = await attaching;
		const staged = attachment.startDelivery();
		expect(
			staged.map((record) =>
				record.kind === "terminal"
					? record.decoded.record.body.case
					: record.kind,
			),
		).toEqual(["viewportFrame", "event", "viewportFrame", "event", "adapter"]);
		expect(staged[staged.length - 1]).toMatchObject({
			kind: "adapter",
			record: { kind: "control", body: { kind: "exit" } },
		});
	});

	it("does not attach after its presentation generation retires", async () => {
		const binding = hmuxStandaloneBinding("session-a", "workspace-a");

		await expect(
			attachStructuredTerminalRecords({
				observerId: "observer-a",
				surfaceId: "surface-a",
				binding,
				sshHosts: [],
				isCurrent: () => false,
			}),
		).rejects.toThrow("structured_terminal_attach_retired");
		expect(mocks.attachLocal).not.toHaveBeenCalled();
		expect(mocks.attachRemote).not.toHaveBeenCalled();
	});

	it("does not publish a delayed receipt into a retired generation", async () => {
		let current = true;
		let resolveAttach!: (value: typeof receipt) => void;
		mocks.attachLocal.mockImplementation(
			() =>
				new Promise<typeof receipt>((resolve) => {
					resolveAttach = resolve;
				}),
		);
		const onAttachReceipt = vi.fn();
		const attaching = attachStructuredTerminalRecords({
			observerId: "observer-retired-receipt",
			surfaceId: "surface-a",
			binding: hmuxStandaloneBinding("session-a", "workspace-a"),
			sshHosts: [],
			isCurrent: () => current,
			onAttachReceipt,
		});
		await vi.waitFor(() => expect(mocks.attachLocal).toHaveBeenCalledOnce());

		current = false;
		let confirmDetach!: () => void;
		mocks.detach.mockReturnValueOnce(new Promise<void>((resolve) => {
			confirmDetach = resolve;
		}));
		let settled = false;
		void attaching.then(() => { settled = true; }, () => { settled = true; });
		resolveAttach(receipt);
		await vi.waitFor(() => {
			expect(mocks.detach).toHaveBeenCalledWith("observer-retired-receipt");
		});
		expect(settled).toBe(false);
		confirmDetach();

		await expect(attaching).rejects.toThrow(
			"structured_terminal_attach_retired",
		);
		expect(onAttachReceipt).not.toHaveBeenCalled();
	});

	it.each([true, false])(
		"uses the hidden SSH gateway's negotiated mode (state only: %s)",
		async (accepted) => {
			const fence = stopFenceFixture({ terminalEpoch: receipt.terminalEpoch });
			const binding = remoteHmuxManagedBinding(
				"session-r",
				"workspace-r",
				"host-r",
				"bridge-r",
				"create-r",
				fence,
			);
			const capabilities = [
				"agent_runtime_state_only_v1",
				"agent_runtime_state_v1",
			];
			const session = { ...fence, sessionClass: "managed", capabilities };
			mocks.resolveRemote.mockResolvedValue({
				target: { hostId: binding.hostId },
				session,
			});
			mocks.attachRemote.mockImplementationOnce((request) => {
				if (!accepted) request.onRecord(viewportFrameRecord(1n).buffer);
				return {
					...receipt,
					stateRevision: accepted ? "0" : "1",
					selectedCapabilities: accepted
						? capabilities
						: ["terminal_viewport_projection_v1"],
				};
			});
			const attached = await attachStructuredTerminalRecordsWithAccess({
				observerId: "observer-r",
				surfaceId: "surface-r",
				access: structuredTerminalPaneAccess(binding, "hidden"),
				binding,
				sshHosts: [],
				requireInitialViewportFrame: true,
			});
			expect(mocks.attachRemote).toHaveBeenCalledWith(
				expect.objectContaining({ access: "hidden", session }),
			);
			expect(attached.runtimeStateOnly).toBe(accepted);
			expect(attached.startDelivery().map((r) => r.kind)).toEqual(
				accepted ? [] : ["terminal"],
			);
		},
	);

	it("changes only the SSH carrier while preserving the record surface", async () => {
		const binding = remoteHmuxStandaloneBinding(
			"session-r",
			"workspace-r",
			"host-r",
			"bridge-r",
		);
		const host = { id: "host-r" } as SshHostConfig;
		const target = { hostId: "host-r" };
		const session = {
			sessionId: binding.sessionId,
			workspaceId: binding.workspaceId,
		};
		const onAttachReceipt = vi.fn();
		mocks.resolveRemote.mockResolvedValue({ target, session });
		await attachStructuredTerminalRecords({
			observerId: "observer-r",
			surfaceId: "surface-r",
			binding,
			sshHosts: [host],
			onAttachReceipt,
		});

		expect(mocks.resolveRemote).toHaveBeenCalledWith([host], binding);
		expect(mocks.attachRemote).toHaveBeenCalledWith({
			observerId: "observer-r",
			surfaceId: "surface-r",
			access: "writer",
			target,
			session,
			onRecord: expect.any(Function),
		});
		expect(onAttachReceipt.mock.calls[0]?.[0].backendCommandUs).toBeUndefined();
		expect(mocks.attachLocal).not.toHaveBeenCalled();
	});

	it("doesn't attach to a managed session whose Host process is gone", async () => {
		const fence = {
			runnerPrincipal: "principal-r",
			runnerInstance: "runner-r",
			channelEpoch: "7",
			hostInstanceId: "host-instance-r",
			terminalEpoch: "terminal-r",
		};
		mocks.resolveRemote.mockResolvedValue({
			target: { hostId: "host-r" },
			session: { ...fence, sessionClass: "managed", hostLiveness: "absent" },
		});
		await expect(
			attachStructuredTerminalRecords({
				observerId: "observer-r",
				surfaceId: "surface-r",
				binding: remoteHmuxManagedBinding(
					"session-r",
					"workspace-r",
					"host-r",
					"bridge-r",
					"create-r",
					fence,
				),
				sshHosts: [],
			}),
		).rejects.toMatchObject({
			code: "remote_hmux_host_absent",
			retryDirective: "never",
		});
		expect(mocks.attachRemote).not.toHaveBeenCalled();
	});

	it("attaches only the exact managed Host generation", async () => {
		const fence = {
			runnerPrincipal: "principal-r",
			runnerInstance: "runner-r",
			channelEpoch: "7",
			hostInstanceId: "host-instance-r",
			terminalEpoch: "terminal-r",
		};
		const binding = remoteHmuxManagedBinding(
			"session-r",
			"workspace-r",
			"host-r",
			"bridge-r",
			"create-r",
			fence,
		);
		mocks.resolveRemote.mockResolvedValue({
			target: { hostId: "host-r" },
			session: {
				sessionId: binding.sessionId,
				workspaceId: binding.workspaceId,
				sessionClass: "managed",
				...fence,
			},
		});

		await attachStructuredTerminalRecords({
			observerId: "observer-r",
			surfaceId: "surface-r",
			binding,
			sshHosts: [{ id: "host-r" } as SshHostConfig],
		});
		expect(mocks.attachRemote).toHaveBeenCalledOnce();

		mocks.attachRemote.mockClear();
		mocks.resolveRemote.mockResolvedValue({
			target: { hostId: "host-r" },
			session: {
				sessionId: binding.sessionId,
				workspaceId: binding.workspaceId,
				sessionClass: "managed",
				...fence,
				terminalEpoch: "replacement-terminal",
			},
		});
		await expect(
			attachStructuredTerminalRecords({
				observerId: "observer-r",
				surfaceId: "surface-r",
				binding,
				sshHosts: [{ id: "host-r" } as SshHostConfig],
			}),
		).rejects.toThrow("remote_hmux_managed_attach_generation_changed");
		expect(mocks.attachRemote).not.toHaveBeenCalled();
	});
});
