// @vitest-environment jsdom

import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AgentConversationMenu } from "@/components/agents/AgentConversationControls";

afterEach(cleanup);

describe("AgentConversationMenu", () => {
	it("keeps the active conversation disabled and delegates another exact id", async () => {
		const onSwitch = vi.fn().mockResolvedValue(undefined);
		const rendered = render(
			<AgentConversationMenu
				activeConversationId="conversation-live"
				conversations={[
					{ id: "conversation-live", title: "Current", mtime: 1 },
					{ id: "conversation-history", title: "Previous", mtime: 0 },
				]}
				disabled={false}
				disabledTitle="disabled"
				freshLabel="새 pane에서 새 대화"
				onError={vi.fn()}
				onLoad={vi.fn()}
				onSwitch={onSwitch}
				resumeLabel="새 pane에서 이어가기"
				triggerTitle="최근 작업 / 새 pane에서 이어가기"
			/>,
		);

		fireEvent.pointerDown(
			rendered.getByRole("button", {
				name: "최근 작업 / 새 pane에서 이어가기",
			}),
			{ button: 0, ctrlKey: false },
		);
		expect(
			await rendered.findByRole("menuitem", {
				name: "새 pane에서 새 대화",
			}),
		).toBeTruthy();
		const current = await rendered.findByRole("menuitem", { name: /Current/ });
		expect(current.hasAttribute("data-disabled")).toBe(true);

		const previous = rendered.getByRole("menuitem", {
			name: /Previous.*새 pane에서 이어가기/,
		});
		fireEvent.click(previous);
		await waitFor(() =>
			expect(onSwitch).toHaveBeenCalledWith({
				kind: "id",
				id: "conversation-history",
			}),
		);
	});

	it("cuts a long title after two lines, and shows all of it while the keyboard is on it", async () => {
		const long = "Write the release notes for the spring update, one line for each change";
		const rendered = render(
			<AgentConversationMenu
				activeConversationId={null}
				conversations={[
					{ id: "long", title: long, mtime: 1 },
					{ id: "next", title: "Next", mtime: 0 },
				]}
				disabled={false}
				disabledTitle="disabled"
				onError={vi.fn()}
				onLoad={vi.fn()}
				onSwitch={vi.fn()}
				triggerTitle="History"
			/>,
		);
		fireEvent.pointerDown(rendered.getByRole("button", { name: "History" }), {
			button: 0,
			ctrlKey: false,
		});
		const entry = await rendered.findByRole("menuitem", { name: new RegExp(long) });
		const title = rendered.getByText(long);
		expect(title.className).toContain("line-clamp-2");
		// A menu entry keeps its text on one line unless told otherwise.
		expect(title.className).toContain("whitespace-normal");
		expect(entry.title).toBe(long);

		// The mouse passing over it moves nothing.
		fireEvent.pointerMove(entry, { pointerType: "mouse" });
		expect(document.activeElement).toBe(entry);
		expect(title.className).toContain("line-clamp-2");

		const next = rendered.getByRole("menuitem", { name: /Next/ });
		fireEvent.keyDown(entry, { key: "ArrowDown" });
		await waitFor(() => expect(document.activeElement).toBe(next));
		fireEvent.keyUp(next, { key: "ArrowDown" });
		fireEvent.keyDown(next, { key: "ArrowUp" });
		await waitFor(() => expect(document.activeElement).toBe(entry));
		expect(title.className).not.toContain("line-clamp");
		fireEvent.keyUp(entry, { key: "ArrowUp" });
		fireEvent.keyDown(entry, { key: "ArrowDown" });
		await waitFor(() => expect(title.className).toContain("line-clamp-2"));
	});
});
