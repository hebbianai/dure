// @vitest-environment jsdom
import { act, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
	resizeAppliedReceiptRecord,
	viewportFrameRecord,
} from "@/test/terminalRecordFixtures";
import { StructuredTerminalView } from "./StructuredTerminalView";
import {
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
