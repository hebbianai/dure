// @vitest-environment jsdom
import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useTerminalContentNote } from "@/lib/terminal/presentation/terminalContentNote";
import {
	closedRecord,
	resizeAppliedReceiptRecord,
	viewportFrameRecord,
} from "@/test/terminalRecordFixtures";
import { StructuredTerminalView } from "./StructuredTerminalView";
import {
	deliverRecord,
	deliverRecords,
	deliverViewportFrame,
	flushFrames,
	installAttachMock,
	mocks,
	registerStructuredTerminalView,
	renderTerminalView,
	resetStructuredTerminalHarness,
	resizeObservers,
	restoreStructuredTerminalHarness,
	semanticResizeCalls,
	sentRecords,
	sizeStructuredHost,
	terminalElement,
} from "./structuredTerminalTestHarness";
import type { AttachmentRecoveryHighWater } from "./structuredTerminalViewportTransportContract";
import { boundRecoveryOfSizeClose } from "./useStructuredTerminalRecoverAttachment";

vi.mock("@/components/workspace/WorkspaceRuntimeContext", async () =>
	(
		await import("./structuredTerminalTestHarness")
	).workspaceRuntimeContextMockFactory(),
);

vi.mock("@/lib/workspace/window/largeViewReturnSourceRuntime", async () =>
	(
		await import("./structuredTerminalTestHarness")
	).largeViewReturnSourceRuntimeMockFactory(),
);

vi.mock("@/lib/workspace/window/currentWindowFocus", async () =>
	(
		await import("./structuredTerminalTestHarness")
	).currentWindowFocusMockFactory(),
);

vi.mock("@/lib/ipc", async () =>
	(await import("./structuredTerminalTestHarness")).ipcMockFactory(),
);

vi.mock("@/store", async () =>
	(await import("./structuredTerminalTestHarness")).storeMockFactory(),
);

vi.mock("@tauri-apps/plugin-clipboard-manager", async () =>
	(
		await import("./structuredTerminalTestHarness")
	).clipboardManagerMockFactory(),
);

vi.mock("@/lib/toast", async () =>
	(await import("./structuredTerminalTestHarness")).toastMockFactory(),
);

vi.mock("@/components/terminal/TerminalViewChrome", async () =>
	(
		await import("./structuredTerminalTestHarness")
	).terminalViewChromeMockFactory(),
);

vi.mock("./TerminalCanvasRenderer", async () =>
	(
		await import("./structuredTerminalTestHarness")
	).terminalCanvasRendererMockFactory(),
);

registerStructuredTerminalView(StructuredTerminalView);

beforeEach(resetStructuredTerminalHarness);
afterEach(restoreStructuredTerminalHarness);

const closedForSize = () =>
	closedRecord(
		"hmux_terminal_too_large",
		"complete viewport requires more than 16777216 capture bytes",
		"reconnect",
	);

/** A Host that shows `maxCells` at most, and a pane of 500 × 50 cells. */
async function attachLargePane(maxCells: number | undefined) {
	const records = installAttachMock(() => ({ maxCells }));
	const pane = { width: 5_000, height: 1_000 };
	const view = renderTerminalView();
	sizeStructuredHost(
		view,
		() => pane.width,
		() => pane.height,
	);
	await waitFor(() => expect(mocks.attach).toHaveBeenCalledOnce());
	await deliverViewportFrame(records[0], { columns: 80, texts: ["ready"] });
	await flushFrames();
	const settle = async (columns: number, rows: number, revision: bigint) => {
		const [resize] = sentRecords("inputIntent").reverse();
		await deliverRecords(
			records[0],
			resizeAppliedReceiptRecord(
				resize?.metadata.recordId ?? 0n,
				columns,
				rows,
			),
			viewportFrameRecord({
				columns,
				texts: Array.from({ length: rows }, () => ""),
				projectionRevision: revision,
			}),
		);
		await flushFrames();
	};
	const resizePane = async (width: number, height: number) => {
		mocks.send.mockClear();
		Object.assign(pane, { width, height });
		await act(async () => {
			for (const observer of resizeObservers)
				observer.callback(
					[{ contentRect: { width, height } } as ResizeObserverEntry],
					{} as ResizeObserver,
				);
		});
		view.rerender(terminalElement("session-a"));
		await flushFrames();
	};
	return { settle, resizePane };
}

it("asks for the whole pane when its Host shows every size", async () => {
	await attachLargePane(undefined);
	expect(semanticResizeCalls()).toMatchObject([{ columns: 500, rows: 50 }]);
});

it("asks for no more cells than its Host can show, until the pane is small enough", async () => {
	const { settle, resizePane } = await attachLargePane(20_000);
	// Three rows of 20 px stay free for the line that says so.
	expect(semanticResizeCalls()).toMatchObject([{ columns: 425, rows: 47 }]);
	await settle(425, 47, 2n);

	await resizePane(4_000, 1_000);
	expect(semanticResizeCalls()).toMatchObject([{ columns: 400, rows: 50 }]);
});

it("asks within the limit once its view has closed for the size", async () => {
	const records = installAttachMock((attach) => ({
		maxCells: attach > 1 ? 20_000 : undefined,
		initialDeliveryRecordCount: attach > 1 ? 1 : 0,
	}));
	const view = renderTerminalView();
	sizeStructuredHost(view, 5_000, 1_000);
	await waitFor(() => expect(mocks.attach).toHaveBeenCalledOnce());
	await deliverViewportFrame(records[0], { columns: 80, texts: ["ready"] });
	await flushFrames();
	expect(semanticResizeCalls()).toMatchObject([{ columns: 500, rows: 50 }]);
	mocks.send.mockClear();

	await deliverRecord(records[0], closedForSize());
	await waitFor(() => expect(mocks.attach).toHaveBeenCalledTimes(2));
	await deliverViewportFrame(records[1], {
		columns: 80,
		texts: ["back"],
		projectionRevision: 10n,
	});
	await flushFrames();
	expect(semanticResizeCalls()).toMatchObject([{ columns: 425, rows: 47 }]);
});

it("stops coming back to a view that keeps closing for its size", async () => {
	const records = installAttachMock((attach) => ({
		maxCells: 20_000,
		initialDeliveryRecordCount: attach > 1 ? 1 : 0,
	}));
	const view = renderTerminalView();
	sizeStructuredHost(view, 800, 400);
	await waitFor(() => expect(mocks.attach).toHaveBeenCalledOnce());
	// Each view shows two frames before it closes: enough to count as progress.
	const showThenClose = async (attach: number) => {
		for (const projectionRevision of [1n, 2n])
			await deliverViewportFrame(records[attach], {
				texts: [`picture ${attach}.${projectionRevision}`, ...Array(19).fill("")],
				projectionRevision: BigInt(attach) * 10n + projectionRevision,
			});
		await deliverRecord(records[attach], closedForSize());
	};
	await showThenClose(0);
	await waitFor(() => expect(mocks.attach).toHaveBeenCalledTimes(2));
	await showThenClose(1);
	await waitFor(() => expect(mocks.attach).toHaveBeenCalledTimes(3));
	await showThenClose(2);

	await waitFor(() =>
		expect(view.getByText("터미널에 연결하지 못했습니다.")).toBeTruthy(),
	);
	await flushFrames();
	expect(mocks.attach).toHaveBeenCalledTimes(3);
});

it.each([
	[
		"the session exits",
		new TextEncoder().encode(
			JSON.stringify({ kind: "control", body: { kind: "exit" } }),
		),
	],
	["the view is refused for good", closedRecord("protocol", "refused", "never")],
])("notes frames that leave out colors or links until %s", async (_, end) => {
	const records = installAttachMock();
	const view = renderTerminalView({ onHmuxSessionExit: vi.fn() });
	sizeStructuredHost(view, 800, 400);
	await waitFor(() => expect(mocks.attach).toHaveBeenCalledOnce());
	const note = renderHook(() => useTerminalContentNote("pane-a"));
	await deliverViewportFrame(records[0], {
		texts: ["a picture", ...Array(19).fill("")],
		contentReduced: true,
	});
	expect(note.result.current).toBe(false);
	await waitFor(() => expect(note.result.current).toBe(true), {
		timeout: 3_000,
	});
	await deliverRecord(records[0], end);
	await waitFor(() => expect(note.result.current).toBe(false));
});

it("comes back as often as closes for the size are far apart", () => {
	const closes = { current: [] as readonly number[] };
	const recovery = {
		current: { state: "armed" } as AttachmentRecoveryHighWater,
	};
	const close = (at: number, code = "hmux_terminal_too_large") =>
		boundRecoveryOfSizeClose(code, closes, recovery, at);
	for (const at of [0, 6_000, 12_000, 18_000]) close(at);
	for (const at of [18_100, 18_200]) close(at, "hmux_resource_limit");
	expect(recovery.current.state).toBe("armed");
	close(19_000);
	expect(recovery.current.state).toBe("waiting_for_seed");
});
