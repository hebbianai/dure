// @vitest-environment jsdom

import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, beforeAll, expect, it, vi } from "vitest";

// CodeMirror reads the platform as it loads.
await vi.hoisted(async () => {
	const { setDesktopPlatform } = await import("@/test/desktopPlatform");
	setDesktopPlatform("macos");
});

import { CodeEditor } from "@/components/editor/CodeEditor";

// jsdom does no layout; CodeMirror measures text ranges when it scrolls.
beforeAll(() => {
	Range.prototype.getClientRects = () =>
		Object.assign([], { item: () => null }) as unknown as DOMRectList;
	Range.prototype.getBoundingClientRect = () => new DOMRect();
});
afterEach(cleanup);

it("Control-Shift-A selects to the start of the line and changes nothing", async () => {
	const onChange = vi.fn();
	const onCursor = vi.fn();
	const { container } = render(
		<CodeEditor
			value={"let a = 1;\nlet b = 2;"}
			fileName="a.ts"
			onChange={onChange}
			onCursor={onCursor}
			reveal={{ id: 1, line: 2, column: 11 }}
		/>,
	);
	// The language, which knows how to comment, loads on its own and then colors
	// the text.
	await waitFor(
		() => expect(container.querySelector(".cm-line span")).not.toBeNull(),
		{
			timeout: 10_000,
		},
	);
	expect(onCursor).toHaveBeenLastCalledWith(2, 11);
	const content = container.querySelector(".cm-content") as HTMLElement;
	// The second press finds the cursor there already.
	for (const _press of [1, 2]) {
		fireEvent.keyDown(content, {
			key: "A",
			keyCode: 65,
			ctrlKey: true,
			shiftKey: true,
		});
		expect(onCursor).toHaveBeenLastCalledWith(2, 1);
	}
	expect(onChange).not.toHaveBeenCalled();
});
