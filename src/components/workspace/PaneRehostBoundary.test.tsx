// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { PaneRehostBoundary } from "./PaneRehostBoundary";
import { StructuredTerminalRecoveryStatus } from "@/components/terminal/structured/StructuredTerminalRecoveryStatus";
import {
	beginPaneActionProgress,
	paneActionSnapshot,
} from "@/lib/workspace/pane/paneActionRegistry";
import { t } from "@/lib/i18n";

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: vi.fn() }));
afterEach(cleanup);

it("keeps the pane mounted, blocks stale input, and restores it after Rehost", () => {
	const view = render(
		<PaneRehostBoundary paneId="term:body">
			<textarea defaultValue="retained draft" />
		</PaneRehostBoundary>,
	);
	const input = view.getByRole("textbox");
	let finish!: () => void;
	act(() => {
		finish = beginPaneActionProgress("term:body", "rehost");
	});
	try {
		expect(screen.getByRole("status").textContent).toContain(
			t("workspace.rehost.progress"),
		);
		expect(input.closest("[inert]")).not.toBeNull();
		// The pane's surface is translucent: what is replaced must not show.
		expect(input.closest("[data-replaced]")?.className).toContain(
			"data-replaced:opacity-0",
		);
		expect(view.queryByRole("textbox")).toBeNull();
		expect(view.container.querySelector("textarea")).toBe(input);
	} finally {
		act(finish);
	}
	// Both the draft and DOM identity survive; the terminal is never remounted.
	expect(input.closest("[data-replaced]")).toBeNull();
	expect(view.getByRole("textbox")).toBe(input);
	expect((input as HTMLTextAreaElement).value).toBe("retained draft");
	expect(view.queryByRole("status")).toBeNull();
});

it("covers the pane in the words of a replacement it didn't ask for, while that runs", () => {
	const view = render(
		<PaneRehostBoundary
			paneId="agent:update"
			replacement="Updating to 0.2.150…"
		>
			<textarea defaultValue="retained draft" />
		</PaneRehostBoundary>,
	);
	const input = view.container.querySelector("textarea")!;
	const status = screen.getByRole("status").textContent;
	expect(status).toContain("Updating to 0.2.150…");
	expect(status).not.toContain(t("workspace.rehost.progress"));
	expect(input.closest("[inert]")).not.toBeNull();
	expect(input.closest("[data-replaced]")).not.toBeNull();

	view.rerender(
		<PaneRehostBoundary paneId="agent:update">
			<textarea defaultValue="retained draft" />
		</PaneRehostBoundary>,
	);
	expect(view.queryByRole("status")).toBeNull();
	expect(view.getByRole("textbox")).toBe(input);
	expect(input.closest("[inert]")).toBeNull();
	expect(input.value).toBe("retained draft");
});

/** The pane with its draft focused, the caret in it, and then covered: the
 * browser takes the focus off what turns inert. */
function coveredWithCaret(outside?: ReactNode) {
	const pane = (replacement?: string) => (
		<>
			<PaneRehostBoundary paneId="agent:focus" replacement={replacement}>
				<textarea defaultValue="retained draft" />
			</PaneRehostBoundary>
			{outside}
		</>
	);
	const view = render(pane());
	const input = view.container.querySelector("textarea")!;
	input.focus();
	input.setSelectionRange(3, 7);
	view.rerender(pane("Updating to 0.2.150…"));
	expect(input.closest("[inert]")).not.toBeNull();
	input.blur();
	input.setSelectionRange(0, 0);
	return { view, input, uncover: () => view.rerender(pane()) };
}

it("gives the focus and the caret back when the cover goes", () => {
	const { input, uncover } = coveredWithCaret();
	expect(document.activeElement).toBe(document.body);

	uncover();

	expect(document.activeElement).toBe(input);
	expect([input.selectionStart, input.selectionEnd]).toEqual([3, 7]);
});

it("leaves the focus where the person put it while the pane was covered", () => {
	const elsewhere = coveredWithCaret(<input aria-label="Elsewhere" />);
	const other = elsewhere.view.getByRole("textbox", { name: "Elsewhere" });
	other.focus();
	elsewhere.uncover();
	expect(document.activeElement).toBe(other);
	cleanup();

	const pressed = coveredWithCaret(<button type="button">Elsewhere</button>);
	fireEvent.pointerDown(
		pressed.view.getByRole("button", { name: "Elsewhere" }),
	);
	pressed.uncover();
	expect(document.activeElement).toBe(document.body);
});

it("leaves content that speaks for itself in view, and only blocks its input", () => {
	const finish = beginPaneActionProgress("agent:card", "rehost");
	try {
		const view = render(
			<PaneRehostBoundary paneId="agent:card" contentSpeaks>
				<button type="button">Card</button>
			</PaneRehostBoundary>,
		);
		const card = view.getByRole("button", { name: "Card" });
		expect(card.closest("[inert]")).not.toBeNull();
		expect(card.closest("[data-replaced]")).toBeNull();
		expect(view.queryByRole("status")).toBeNull();
	} finally {
		finish();
	}
});

it("does not show another pane's Rehost progress", () => {
	const finish = beginPaneActionProgress("term:other", "rehost");
	try {
		const view = render(
			<PaneRehostBoundary paneId="term:unaffected">
				<button type="button">Continue</button>
			</PaneRehostBoundary>,
		);
		expect(view.queryByRole("status")).toBeNull();
		expect(view.getByRole("button").closest("[inert]")).toBeNull();
	} finally {
		finish();
	}
});

it("suppresses transient recovery and automatic Resume until the explicit action settles", async () => {
	const paneId = "term:automatic";
	const resume = vi.fn(async () => {});
	const finish = beginPaneActionProgress(paneId, "rehost");
	const view = render(
		<StructuredTerminalRecoveryStatus
			paneId={paneId}
			error="session_exited"
			attachRecovery={{
				ownerKey: "fixture-runtime",
				automatic: true,
				intent: "resume",
				context: "pane=term:automatic",
				resume,
			}}
		/>,
	);
	try {
		expect(view.queryByRole("button")).toBeNull();
		expect(resume).not.toHaveBeenCalled();
		expect(paneActionSnapshot(paneId)?.actions).not.toContain("resume");
	} finally {
		await act(async () => {
			finish();
		});
	}
	// A genuine failure still offers the normal recovery path after settlement.
	expect(resume).toHaveBeenCalledOnce();
	expect(view.queryByRole("status")).not.toBeNull();
});
