// @vitest-environment jsdom
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentChatVirtualTimeline } from "@/components/agents/chat/AgentChatVirtualTimeline";
import { ChatComposerShell } from "@/components/agents/chat/ChatComposerShell";
import { CornerNotice } from "@/components/common/CornerNotice";
import { BriefToasts } from "@/components/Toaster";
import { t } from "@/lib/i18n";
import { dismissToast, showErrorToast } from "@/lib/toast";

describe("a notice and a composer on screen", () => {
	const WINDOW = 800;
	const COMPOSER_TOP = 700;
	let toast: number | undefined;
	let shown: boolean;
	let resized: Set<() => void>;
	let watched: Element[];

	beforeEach(() => {
		shown = true;
		resized = new Set();
		watched = [];
		vi.stubGlobal(
			"ResizeObserver",
			class {
				tell: () => void;
				observed = new Set<Element>();
				constructor(told: (entries: unknown[]) => void) {
					// As a browser does, it reports each element it observes with
					// its size; @floating-ui/dom 1.8.1 updates only for those.
					this.tell = () =>
						told(
							[...this.observed].map((target) => ({
								target,
								contentRect: target.getBoundingClientRect(),
							})),
						);
					resized.add(this.tell);
				}
				observe(element: Element) {
					this.observed.add(element);
				}
				unobserve(element: Element) {
					this.observed.delete(element);
				}
				disconnect() {
					resized.delete(this.tell);
				}
			},
		);
		vi.stubGlobal(
			"IntersectionObserver",
			class {
				observe(element: Element) {
					watched.push(element);
				}
				disconnect() {}
			},
		);
		// jsdom lays nothing out: the composer stands at the bottom of the
		// window, and a notice as far above it as its margin says.
		vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
			if (this.closest('[role="log"]') && this.querySelector(":scope > button")) {
				return DOMRect.fromRect({ x: 589, y: 660, width: 32, height: 32 });
			}
			const composer = this.querySelector("form") || this.closest("form");
			const lift = Number.parseFloat((this as HTMLElement).style?.marginBottom || "0");
			return composer
				? DOMRect.fromRect({ x: 0, y: COMPOSER_TOP, width: 1000, height: shown ? WINDOW - COMPOSER_TOP : 0 })
				: DOMRect.fromRect({ x: 600, y: 730 - lift, width: 380, height: 50 });
		});
	});
	afterEach(() => {
		if (toast !== undefined) act(() => dismissToast(toast as number));
		toast = undefined;
		cleanup();
		vi.restoreAllMocks();
		vi.unstubAllGlobals();
	});

	const composer = (
		<ChatComposerShell
			onSubmit={() => {}}
			input={{ value: "", onValueChange: () => {} }}
			controls={<button type="button">Opus</button>}
			action={<button type="submit">Send</button>}
		/>
	);
	const bottomOf = (notice: Element | null | undefined) => {
		if (!notice) throw new Error("no notice");
		return notice.getBoundingClientRect().bottom;
	};
	const corner = () => screen.getByText("Corner").parentElement;

	it.each([undefined, "pane-1"])("keeps a report off the composer's control row (pane: %s)", (paneId) => {
		render(
			<>
				{composer}
				<BriefToasts paneId={paneId} className="absolute inset-x-0 bottom-4" />
			</>,
		);
		act(() => {
			toast = showErrorToast("Couldn't move the pane", { paneId });
		});
		const column = screen.getByRole("alert").parentElement;
		const controls = screen.getByRole("button", { name: "Opus" }).getBoundingClientRect();
		expect(bottomOf(column)).toBeLessThan(controls.top);
	});

	it("moves the corner notice up when a composer opens and back when it goes", () => {
		const page = (open: boolean) => (
			<>
				<CornerNotice>
					<p>Corner</p>
				</CornerNotice>
				{open && composer}
			</>
		);
		const { rerender } = render(page(false));
		expect(bottomOf(corner())).toBe(780);
		rerender(page(true));
		expect(bottomOf(corner())).toBeLessThan(COMPOSER_TOP);
		rerender(page(false));
		expect(bottomOf(corner())).toBe(780);
	});

	it("keeps both kinds of notice above Jump to latest only while it shows", () => {
		const page = () => (
			<>
				<AgentChatVirtualTimeline items={[]} />
				{composer}
				<CornerNotice><p>Corner</p></CornerNotice>
				<BriefToasts className="absolute inset-x-0 bottom-4" />
			</>
		);
		const { rerender } = render(page());
		act(() => { toast = showErrorToast("Report"); });
		const column = screen.getByRole("alert").parentElement;
		const scroller = screen.getByRole("log").firstElementChild;
		const measure = (height: number, content: number) => {
			Object.defineProperties(scroller, {
				offsetHeight: { configurable: true, value: height },
				clientHeight: { configurable: true, value: height },
				scrollHeight: { configurable: true, value: content },
			});
			rerender(page());
		};
		const jump = () => screen.queryByRole("button", { name: t("agents.chat.scrollToLatest") });
		const bottoms = () => [bottomOf(corner()), bottomOf(column)];
		expect(jump()).toBeNull();
		expect(bottoms()).toEqual([692, 692]);
		measure(100, 200);
		expect(jump()).toBeTruthy();
		expect(bottoms()).toEqual([652, 652]);
		for (const tell of [...resized]) tell();
		expect(bottoms()).toEqual([652, 652]);
		// A hidden timeline has no evidence that the reader reached the end.
		measure(0, 0);
		expect(jump()).toBeTruthy();
		measure(100, 200);
		expect(bottoms()).toEqual([652, 652]);
		measure(100, 100);
		expect(jump()).toBeNull();
		expect(bottoms()).toEqual([692, 692]);
	});

	it("follows a composer whose tab was in the background when the notice came", () => {
		shown = false;
		render(
			<>
				{composer}
				<CornerNotice>
					<p>Corner</p>
				</CornerNotice>
			</>,
		);
		expect(bottomOf(corner())).toBe(780);
		expect(watched).toEqual([]);
		shown = true;
		for (const tell of [...resized]) tell();
		expect(bottomOf(corner())).toBeLessThan(COMPOSER_TOP);
		// Its moves are told from now on, with no change of its size.
		expect(watched.some((element) => element.querySelector("form"))).toBe(true);
	});

	it("does not move for a drawing of a composer", () => {
		render(
			<>
				<div inert>{composer}</div>
				<CornerNotice>
					<p>Corner</p>
				</CornerNotice>
			</>,
		);
		expect(bottomOf(corner())).toBe(780);
	});
});
