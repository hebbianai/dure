import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ChatComposerShell } from "@/components/agents/chat/ChatComposerShell";
import { CornerNotice } from "@/components/common/CornerNotice";
import { BriefToasts } from "@/components/Toaster";
import { dismissToast, showErrorToast } from "@/lib/toast";
import { noticeLift } from "@/lib/ui/composerClearance";

const box = (left: number, top: number, right: number, bottom: number) => ({ left, top, right, bottom });

describe("noticeLift", () => {
	const notice = box(100, 740, 400, 784);
	const composer = (place: ReturnType<typeof box>, controls = place) => ({ place, controls });

	it("leaves a notice where no composer is below it", () => {
		expect(noticeLift(notice, 0, [])).toBe(0);
		expect(noticeLift(notice, 0, [composer(box(400, 700, 900, 800))])).toBe(0);
		expect(noticeLift(notice, 0, [composer(box(0, 300, 500, 400))])).toBe(0);
	});

	it("raises it above the composer it would cover", () => {
		expect(784 - noticeLift(notice, 0, [composer(box(0, 700, 500, 800))])).toBe(692);
	});

	it("raises it above the next composer too when the first sends it there", () => {
		const composers = [composer(box(0, 640, 200, 690)), composer(box(200, 700, 500, 800))];
		expect(784 - noticeLift(notice, 0, composers)).toBe(632);
	});

	it("clears only the controls where the pane has no room above the rest", () => {
		const tall = composer(box(0, 520, 500, 800), box(0, 720, 500, 792));
		expect(784 - noticeLift(notice, 500, [tall])).toBe(712);
	});

	it("never goes past the top of the pane", () => {
		expect(noticeLift(notice, 730, [composer(box(0, 735, 500, 800))])).toBe(10);
	});
});

describe("a notice and a composer on screen", () => {
	const WINDOW = 800;
	const COMPOSER_TOP = 700;
	let toast: number | undefined;

	beforeEach(() => {
		// jsdom lays nothing out: the composer stands at the bottom of the
		// window, and a notice as far above it as its margin says.
		vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
			const composer = this.querySelector("form") || this.closest("form");
			const lift = Number.parseFloat((this as HTMLElement).style?.marginBottom || "0");
			return composer
				? DOMRect.fromRect({ x: 0, y: COMPOSER_TOP, width: 1000, height: WINDOW - COMPOSER_TOP })
				: DOMRect.fromRect({ x: 600, y: 730 - lift, width: 380, height: 50 });
		});
	});
	afterEach(() => {
		if (toast !== undefined) act(() => dismissToast(toast as number));
		toast = undefined;
		cleanup();
		vi.restoreAllMocks();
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
