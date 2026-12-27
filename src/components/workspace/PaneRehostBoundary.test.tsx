// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
} from "@testing-library/react";
import { createDockview, type DockviewPanelApi } from "dockview-react";
import { memo, useRef } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { PaneRehostBoundary } from "./PaneRehostBoundary";
import { usePaneInputFocus } from "./usePaneInputFocus";
import { StructuredTerminalRecoveryStatus } from "@/components/terminal/structured/StructuredTerminalRecoveryStatus";
import {
	beginPaneActionProgress,
	paneActionSnapshot,
} from "@/lib/workspace/pane/paneActionRegistry";
import { t } from "@/lib/i18n";
import { CurrentWindowFocusAuthority } from "@/lib/workspace/window/currentWindowFocus";

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: vi.fn() }));
const cleanups: (() => void)[] = [];
afterEach(() => {
	cleanup();
	for (const end of cleanups.splice(0).reverse()) end();
	vi.unstubAllGlobals();
});

/** A pane as the boundary takes it, outside a dock. */
function pane(id: string) {
	return {
		id,
		group: { element: document.createElement("div") },
		getWindow: () => window,
	};
}

it("keeps the pane mounted, blocks stale input, and restores it after Rehost", () => {
	const view = render(
		<PaneRehostBoundary pane={pane("term:body")}>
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

it("keeps a compact card interactive when it presents the finish action", () => {
	const view = render(
		<PaneRehostBoundary
			pane={pane("agent:compact")}
			contentSpeaks
			replacement={t("agents.restart.unfinished")}
			replacementAction={<button type="button">{t("agents.restart.finish")}</button>}
		>
			<button type="button">{t("agents.restart.finish")}</button>
		</PaneRehostBoundary>,
	);
	const action = view.getByRole("button", { name: t("agents.restart.finish") });
	expect(action.closest("[inert]")).toBeNull();
	expect(action.closest("[data-replaced]")).toBeNull();
});

it("covers the pane in the words of a replacement it didn't ask for, while that runs", () => {
	const view = render(
		<PaneRehostBoundary
			pane={pane("agent:update")}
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
		<PaneRehostBoundary pane={pane("agent:update")}>
			<textarea defaultValue="retained draft" />
		</PaneRehostBoundary>,
	);
	expect(view.queryByRole("status")).toBeNull();
	expect(view.getByRole("textbox")).toBe(input);
	expect(input.closest("[inert]")).toBeNull();
	expect(input.value).toBe("retained draft");
});

/** A pane in a real dock, in a window that takes input, with an input
 * outside it. */
function dockedPane() {
	let nativeFocus!: (focused: boolean) => void;
	const authority = new CurrentWindowFocusAuthority(false, {
		listen: (listener) => {
			nativeFocus = listener;
			return new Promise(() => {});
		},
		read: () => new Promise(() => {}),
	});
	cleanups.push(authority.subscribe(() => {}));
	nativeFocus(false);
	vi.stubGlobal("__dureCurrentWindowFocusAuthorityV1", authority);
	authority.updateFallback(true);
	nativeFocus(true);
	const container = document.createElement("div");
	const elsewhere = document.createElement("input");
	document.body.append(container, elsewhere);
	let element!: HTMLElement;
	const dock = createDockview(container, {
		createComponent: () => {
			element = document.createElement("div");
			return { element, init() {} };
		},
	});
	const panel = dock.addPanel({ id: "agent:docked", component: "test" });
	dock.layout(800, 600);
	panel.api.setActive();
	cleanups.push(() => {
		dock.dispose();
		container.remove();
		elsewhere.remove();
	});
	return { api: panel.api, element, elsewhere };
}

/** The pane's input as a terminal or a composer holds it, through the
 * pane's one focus request. A new `epoch` is a new input, as a terminal's
 * after it reattaches. */
function PaneInput({
	api,
	ready,
	epoch,
}: {
	api: DockviewPanelApi;
	ready: boolean;
	epoch: number;
}) {
	const ref = useRef<HTMLTextAreaElement>(null);
	usePaneInputFocus({ paneApi: api, inputRef: ref, inputReady: ready });
	return (
		<textarea
			key={epoch}
			ref={ref}
			aria-label="Input"
			disabled={!ready}
			defaultValue="retained draft"
		/>
	);
}
/** A composer that nothing renders again while the pane is covered. */
const StillInput = memo(PaneInput);

const UPDATING = "Updating to 0.2.150…";

/** The docked pane's input, focused with the caret in it. */
function focusedWithCaret(element: HTMLElement) {
	const input = element.querySelector("textarea")!;
	act(() => {
		input.focus();
		input.setSelectionRange(3, 7);
	});
	return input;
}

/** What the browser does to an input that turns inert or disabled: it takes
 * the focus off it at its next style update. */
function browserTakesFocus(input: HTMLTextAreaElement) {
	act(() => {
		input.blur();
		input.setSelectionRange(0, 0);
	});
	expect(document.activeElement).toBe(document.body);
}

/** The docked pane with a terminal's input, focused with the caret in it.
 * `show` renders it covered or not, ready or not, and as which input. */
function focusedTerminal(onRestart?: () => void) {
	const docked = dockedPane();
	const view = (cover: boolean, ready: boolean, epoch: number) => (
		<PaneRehostBoundary
			pane={docked.api}
			replacement={cover ? UPDATING : undefined}
			replacementAction={onRestart && <button type="button" onClick={onRestart}>Restart</button>}
		>
			<PaneInput api={docked.api} ready={ready} epoch={epoch} />
		</PaneRehostBoundary>
	);
	const rendered = render(view(false, true, 1), { container: docked.element });
	const before = focusedWithCaret(docked.element);
	return {
		...docked,
		before,
		show: (cover: boolean, ready: boolean, epoch = 1) =>
			rendered.rerender(view(cover, ready, epoch)),
		/** The new session attached: a new input, ready. */
		attached: () => {
			rendered.rerender(view(false, true, 2));
			const after = docked.element.querySelector("textarea")!;
			expect(after).not.toBe(before);
			return after;
		},
	};
}

it("hands keyboard focus on the cover action to the replacement terminal", () => {
	const restart = vi.fn();
	const pane = focusedTerminal(restart);
	pane.show(true, true);
	const button = screen.getByRole("button", { name: "Restart" });
	act(() => button.focus());
	fireEvent.keyDown(button, { key: "Enter" });
	// jsdom does not generate the browser's click for Enter.
	fireEvent.click(button, { detail: 0 });
	expect(restart).toHaveBeenCalledOnce();
	expect(document.activeElement).toBe(button);
	const after = pane.attached();
	expect(document.activeElement).toBe(after);
	expect([after.selectionStart, after.selectionEnd]).toEqual([3, 7]);
});

it("gives a terminal's new input the focus and caret once it is ready after the restart", () => {
	const pane = focusedTerminal();
	// Its agent ended: the input turns inert and disabled at once, and the
	// browser moves the focus off it after that. jsdom blurs no disabled
	// input, so the test lets the browser act before it disables this one.
	pane.show(true, true);
	expect(pane.before.closest("[inert]")).not.toBeNull();
	browserTakesFocus(pane.before);
	pane.show(true, false);
	// Still disabled right after the cover, until the new session attaches.
	pane.show(false, false);
	expect(document.activeElement).toBe(document.body);

	const after = pane.attached();
	expect(document.activeElement).toBe(after);
	expect([after.selectionStart, after.selectionEnd]).toEqual([3, 7]);
});

it("gives the focus back also when the terminal lost it a moment before the cover came", () => {
	const pane = focusedTerminal();
	// Its transport went first: the input was disabled, and the browser took
	// the focus off it, before the agent read as ended.
	browserTakesFocus(pane.before);
	pane.show(false, false);
	pane.show(true, false);
	pane.show(false, false);

	const after = pane.attached();
	expect(document.activeElement).toBe(after);
	expect([after.selectionStart, after.selectionEnd]).toEqual([3, 7]);
});

it("gives no focus back that the terminal lost before a press elsewhere", () => {
	const pane = focusedTerminal();
	browserTakesFocus(pane.before);
	pane.show(false, false);
	fireEvent.pointerDown(pane.elsewhere);
	pane.show(true, false);
	pane.show(false, false);

	pane.attached();
	expect(document.activeElement).toBe(document.body);
});

/** The docked pane with a composer that nothing renders again meanwhile,
 * focused with the caret in it, then covered. */
function coveredComposer() {
	const docked = dockedPane();
	const view = (cover: boolean) => (
		<PaneRehostBoundary
			pane={docked.api}
			replacement={cover ? UPDATING : undefined}
		>
			<StillInput api={docked.api} ready epoch={1} />
		</PaneRehostBoundary>
	);
	const rendered = render(view(false), { container: docked.element });
	const input = focusedWithCaret(docked.element);
	rendered.rerender(view(true));
	browserTakesFocus(input);
	return { ...docked, input, uncover: () => rendered.rerender(view(false)) };
}

it("gives a composer that stays mounted its focus and caret back when the cover goes", () => {
	const covered = coveredComposer();
	covered.uncover();
	expect(document.activeElement).toBe(covered.input);
	expect([covered.input.selectionStart, covered.input.selectionEnd]).toEqual([
		3, 7,
	]);
});

it("leaves the focus where the person put it while the pane was covered", () => {
	const focusedElsewhere = coveredComposer();
	act(() => focusedElsewhere.elsewhere.focus());
	focusedElsewhere.uncover();
	expect(document.activeElement).toBe(focusedElsewhere.elsewhere);
	cleanup();
	for (const end of cleanups.splice(0).reverse()) end();

	const pressedElsewhere = coveredComposer();
	fireEvent.pointerDown(pressedElsewhere.elsewhere);
	pressedElsewhere.uncover();
	expect(document.activeElement).toBe(document.body);
});

it("takes a press on the cover as asking for the focus of this pane", () => {
	const covered = coveredComposer();
	const cover = covered.element.querySelector<HTMLElement>('[role="status"]')!;
	fireEvent.pointerDown(cover);
	expect(fireEvent.mouseDown(cover)).toBe(false);
	covered.uncover();
	expect(document.activeElement).toBe(covered.input);
	expect([covered.input.selectionStart, covered.input.selectionEnd]).toEqual([
		3, 7,
	]);
});

it("asks no focus back for a pane that didn't have it", () => {
	const docked = dockedPane();
	const view = (cover: boolean) => (
		<PaneRehostBoundary
			pane={docked.api}
			replacement={cover ? UPDATING : undefined}
		>
			<PaneInput api={docked.api} ready epoch={1} />
		</PaneRehostBoundary>
	);
	const rendered = render(view(false), { container: docked.element });
	act(() => docked.elsewhere.focus());
	rendered.rerender(view(true));
	rendered.rerender(view(false));
	expect(document.activeElement).toBe(docked.elsewhere);
});

it("leaves content that speaks for itself in view, and only blocks its input", () => {
	const finish = beginPaneActionProgress("agent:card", "rehost");
	try {
		const view = render(
			<PaneRehostBoundary pane={pane("agent:card")} contentSpeaks>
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
			<PaneRehostBoundary pane={pane("term:unaffected")}>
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
