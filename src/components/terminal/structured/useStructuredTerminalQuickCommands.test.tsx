// @vitest-environment jsdom

import { create } from "@bufbuild/protobuf";
import { act, renderHook } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import {
	type InputReceipt,
	InputReceiptSchema,
	InputRefusalReason,
	InputRefusedSchema,
	InputWrittenToPtySchema,
} from "@/contracts/terminalStateProtocol";
import {
	type CliPaneActionDependencies,
	dispatchCliPaneActionRequest,
} from "@/lib/cli/cliPaneActions";
import {
	invokePaneAction,
	registerPaneActions,
} from "@/lib/workspace/pane/paneActionRegistry";
import { readPaneHeldDraft } from "@/lib/workspace/pane/paneHeldDraft";
import { capturePaneQuickCommandTarget } from "@/lib/workspace/pane/paneQuickCommandTarget";
import { useStructuredTerminalQuickCommands } from "./useStructuredTerminalQuickCommands";

describe("ordinary terminal pane input", () => {
	it.each([false, true])(
		"keeps input on its admitted attachment (replaced=%s)",
		async (replaced) => {
			const paneId = "pane-attachment-claim";
			const removeStatus = registerPaneActions({
				owner: {},
				paneId,
				status: "attached",
				actions: {},
			});
			const receiptObserverRef = {
				current: undefined as ((receipt: InputReceipt) => void) | undefined,
			};
			const sendUserInput = vi.fn(() => {
				queueMicrotask(() =>
					receiptObserverRef.current?.(
						create(InputReceiptSchema, {
							inReplyToRecordId: 1n,
							outcome: {
								case: "writtenToPty",
								value: create(InputWrittenToPtySchema),
							},
						}),
					),
				);
				return 1n;
			});
			const options = {
				paneId,
				surfaceId: "fixture-surface",
				attachmentId: "attachment-original",
				terminalEpoch: "epoch-original",
				inputReady: true,
				observerIdRef: { current: "attachment-original" },
				receiptObserverRef,
				heldDraftObserverRef: { current: undefined },
				readLatestCompleteFrame: () => null,
				sendUserInput,
				sendFirstSize: vi.fn(),
				focus: vi.fn(),
			};
			const view = renderHook(
				(props) => useStructuredTerminalQuickCommands(props),
				{ initialProps: options },
			);
			const complete = vi.fn<CliPaneActionDependencies["complete"]>(
				async () => {},
			);
			try {
				await dispatchCliPaneActionRequest(
					{
						reqId: "attachment-request",
						action: "pane.act",
						params: {
							targetPanelId: paneId,
							actionId: "terminal.input",
							arguments: { text: "original input", appendEnter: false },
						},
					},
					{
						claim: async () => {
							act(() =>
								view.rerender(
									replaced
										? {
												...options,
												attachmentId: "attachment-new",
												terminalEpoch: "epoch-new",
												observerIdRef: { current: "attachment-new" },
											}
										: { ...options, focus: vi.fn() },
								),
							);
							return true;
						},
						complete,
						isFallbackWindow: () => false,
						delay: async () => {},
					},
				);
				expect(sendUserInput).toHaveBeenCalledTimes(replaced ? 0 : 1);
				expect(complete.mock.calls[0][1]).toMatchObject(
					replaced
						? { ok: false, error: { code: "pane_changed" } }
						: { ok: true, pane: { result: { outcome: "applied" } } },
				);
			} finally {
				view.unmount();
				removeStatus();
			}
		},
	);

	it.each([false, true])(
		"preserves editor focus during PTY delivery with appendEnter=%s",
		async (appendEnter) => {
			const paneId = "term:ssh-test";
			const removeStatus = registerPaneActions({
				owner: {},
				paneId,
				status: "attached",
				actions: {},
			});
			let recordId = 40n;
			const editor = document.createElement("textarea");
			const terminal = document.createElement("textarea");
			editor.value = "unfinished draft";
			document.body.append(editor, terminal);
			editor.focus();
			editor.setSelectionRange(3, 7);
			const options = {
				paneId,
				surfaceId: "main:space:term:ssh-test",
				attachmentId: "attachment-1",
				terminalEpoch: "terminal-1",
				inputReady: true,
				observerIdRef: { current: "attachment-1" },
				receiptObserverRef: {
					current: undefined as ((receipt: InputReceipt) => void) | undefined,
				},
				heldDraftObserverRef: { current: undefined },
				readLatestCompleteFrame: () => null,
				sendUserInput: vi.fn(() => ++recordId),
				sendFirstSize: vi.fn(),
				focus: vi.fn(() => terminal.focus()),
			};
			const view = renderHook(() =>
				useStructuredTerminalQuickCommands(options),
			);
			try {
				let settled = false;
				const result = invokePaneAction(paneId, "terminal.input", {
					text: "hostname",
					appendEnter,
				}).then((value) => {
					settled = true;
					return value;
				});
				await Promise.resolve();
				expect(options.sendUserInput).toHaveBeenCalledOnce();
				expect(document.activeElement).toBe(editor);
				expect([editor.selectionStart, editor.selectionEnd]).toEqual([3, 7]);
				expect(settled).toBe(false);
				const deliver = (id: bigint) =>
					options.receiptObserverRef.current?.(
						create(InputReceiptSchema, {
							inReplyToRecordId: id,
							outcome: {
								case: "writtenToPty",
								value: create(InputWrittenToPtySchema),
							},
						}),
					);
				deliver(99n);
				expect(options.sendUserInput).toHaveBeenCalledOnce();
				deliver(41n);
				if (appendEnter) {
					expect(options.sendUserInput).toHaveBeenCalledTimes(2);
					expect(settled).toBe(false);
					deliver(42n);
				}
				expect(await result).toMatchObject({
					ok: true,
					result: { outcome: "applied" },
				});
				expect(document.activeElement).toBe(editor);
				expect(options.focus).not.toHaveBeenCalled();
				const menuTarget = capturePaneQuickCommandTarget(options.surfaceId);
				expect(menuTarget).toBeDefined();
				const menuInput = menuTarget?.({
					id: "menu",
					label: "Status",
					text: "hostname",
					appendEnter: false,
				});
				expect(document.activeElement).toBe(terminal);
				deliver(recordId);
				await menuInput;
				editor.focus();
				const lateInput = menuTarget?.(
					{ id: "late", label: "", text: "", appendEnter: false },
					{ keepFocus: true },
				);
				expect(document.activeElement).toBe(editor);
				deliver(recordId);
				await lateInput;
				const interrupted = invokePaneAction(paneId, "terminal.input", {
					text: "hostname",
					appendEnter: true,
				});
				view.unmount();
				expect(await interrupted).toMatchObject({
					ok: true,
					result: { outcome: "failed", error: { retryable: false } },
				});
				expect(options.sendUserInput).toHaveBeenCalledTimes(
					appendEnter ? 5 : 4,
				);
				expect(
					await invokePaneAction(paneId, "terminal.input", {
						text: "hostname",
					}),
				).toMatchObject({
					ok: false,
					error: { code: "pane_action_unavailable" },
				});
			} finally {
				view.unmount();
				removeStatus();
				editor.remove();
				terminal.remove();
			}
		},
	);
});

describe("the unsent text that holds the agent's messages", () => {
	const written = (recordId: bigint) =>
		create(InputReceiptSchema, {
			inReplyToRecordId: recordId,
			outcome: { case: "writtenToPty", value: create(InputWrittenToPtySchema) },
		});
	const refused = (recordId: bigint, reason: InputRefusalReason) =>
		create(InputReceiptSchema, {
			inReplyToRecordId: recordId,
			outcome: {
				case: "refused",
				value: create(InputRefusedSchema, { reason }),
			},
		});

	it("is published for the pane and decided on its own receipt", async () => {
		const surfaceId = "main:space:agent-held";
		let recordId = 70n;
		const options = {
			paneId: "agent-held",
			surfaceId,
			attachmentId: "attachment-1",
			terminalEpoch: "terminal-1",
			inputReady: true,
			observerIdRef: { current: "attachment-1" },
			receiptObserverRef: {
				current: undefined as ((receipt: InputReceipt) => void) | undefined,
			},
			heldDraftObserverRef: {
				current: undefined as
					| ((draft: { revision: bigint; preview: string } | undefined) => void)
					| undefined,
			},
			readLatestCompleteFrame: () => null,
			sendUserInput: vi.fn(() => ++recordId),
			sendFirstSize: vi.fn(),
			focus: vi.fn(),
		};
		const view = renderHook(() => useStructuredTerminalQuickCommands(options));
		try {
			act(() =>
				options.heldDraftObserverRef.current?.({
					revision: 4n,
					preview: "fix the flaky test",
				}),
			);
			const pane = readPaneHeldDraft(surfaceId);
			expect(pane.draft).toEqual({
				revision: 4n,
				preview: "fix the flaky test",
			});
			expect(pane.resolve).toBeDefined();

			const sent = pane.resolve?.(4n, "submit");
			expect(options.sendUserInput).toHaveBeenCalledOnce();
			// A second decision while the first is unsettled writes nothing.
			expect(await pane.resolve?.(4n, "clear")).toBe("unavailable");
			expect(options.sendUserInput).toHaveBeenCalledOnce();
			options.receiptObserverRef.current?.(written(71n));
			expect(await sent).toBe("written");

			const stale = pane.resolve?.(4n, "clear");
			options.receiptObserverRef.current?.(
				refused(72n, InputRefusalReason.DRAFT_CHANGED),
			);
			expect(await stale).toBe("changed");

			const refusedOtherwise = pane.resolve?.(4n, "clear");
			options.receiptObserverRef.current?.(
				refused(73n, InputRefusalReason.AUTHORIZATION_DENIED),
			);
			expect(await refusedOtherwise).toBe("unavailable");

			act(() => options.heldDraftObserverRef.current?.(undefined));
			expect(readPaneHeldDraft(surfaceId).draft).toBeUndefined();
			act(() =>
				options.heldDraftObserverRef.current?.({
					revision: 5n,
					preview: "again",
				}),
			);
		} finally {
			view.unmount();
		}
		expect(
			readPaneHeldDraft(surfaceId),
			"the text lives only as long as the pane",
		).toEqual({});
	});

	it("is shown but cannot be decided while the pane cannot write", () => {
		const surfaceId = "main:space:agent-read-only";
		const options = {
			surfaceId,
			attachmentId: "attachment-1",
			terminalEpoch: "terminal-1",
			inputReady: false,
			observerIdRef: { current: "attachment-1" },
			receiptObserverRef: { current: undefined },
			heldDraftObserverRef: {
				current: undefined as
					| ((draft: { revision: bigint; preview: string } | undefined) => void)
					| undefined,
			},
			readLatestCompleteFrame: () => null,
			sendUserInput: vi.fn(() => 1n),
			sendFirstSize: vi.fn(),
			focus: vi.fn(),
		};
		const view = renderHook(() => useStructuredTerminalQuickCommands(options));
		try {
			act(() =>
				options.heldDraftObserverRef.current?.({
					revision: 2n,
					preview: "text",
				}),
			);
			expect(readPaneHeldDraft(surfaceId)).toEqual({
				draft: { revision: 2n, preview: "text" },
			});
		} finally {
			view.unmount();
		}
	});
});
