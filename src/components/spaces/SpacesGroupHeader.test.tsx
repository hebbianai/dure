// @vitest-environment jsdom

import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SpacesGroupHeader } from "@/components/spaces/SpacesGroupHeader";
import { t } from "@/lib/i18n";

const thisWindow = vi.hoisted(() => ({ label: undefined as string | undefined }));
vi.mock("@/lib/platform/windowBroadcast", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/platform/windowBroadcast")>()),
	currentWindowLabel: () => thisWindow.label,
}));

afterEach(() => {
	cleanup();
	thisWindow.label = undefined;
});

function header(attentionCount?: number, programStatusCount?: number) {
	return (
		<SpacesGroupHeader
			desktop={{ id: "desktop-1", name: "Main" }}
			isDropTarget={false}
			canClose
			onActivate={vi.fn()}
			onAddAgent={vi.fn()}
			onAddTerminal={vi.fn()}
			attentionCount={attentionCount}
			programStatusCount={programStatusCount}
		/>
	);
}

describe("SpacesGroupHeader attention rollup", () => {
	it("counts sessions that need a human next to the desktop name", () => {
		render(header(3));
		const rollup = screen.getByLabelText("주의 필요 3개");
		expect(rollup.textContent).toContain("3");
	});

	it("stays silent when nothing needs attention — SOUL의 침묵 예산", () => {
		render(header(0));
		expect(screen.queryByLabelText(/주의 필요/)).toBeNull();
	});

	it("keeps a terminal program's own waiting count apart from Host attention", () => {
		render(header(2, 1));
		expect(screen.getByLabelText("주의 필요 2개").textContent).toContain("2");
		expect(
			screen.getByLabelText(t("spaces.group.programStatusCount", { n: 1 }))
				.textContent,
		).toContain("1");
	});

	it("speaks for a waiting program even when Host attention has nothing to say", () => {
		render(header(0, 3));
		expect(screen.queryByLabelText(/주의 필요/)).toBeNull();
		expect(
			screen.getByLabelText(t("spaces.group.programStatusCount", { n: 3 })),
		).toBeTruthy();
	});

	it("draws no program count when nothing reports waiting", () => {
		render(header(0, 0));
		expect(
			screen.queryByLabelText(t("spaces.group.programStatusCount", { n: 0 })),
		).toBeNull();
	});
});

describe("SpacesGroupHeader add menu", () => {
	const HELD = { id: "held", name: "chat-a", kind: "popout" } as const;
	const addMenu = (name: string) =>
		screen.queryByRole("button", { name: t("spaces.desktop.addTo", { name }) });
	function heading(desktop: { id: string; name: string; kind?: "popout" }) {
		return (
			<SpacesGroupHeader
				desktop={desktop}
				isDropTarget={false}
				canClose
				onActivate={vi.fn()}
				onAddAgent={vi.fn()}
				onAddTerminal={vi.fn()}
			/>
		);
	}

	it("is offered on the heading of a Space this window shows", () => {
		thisWindow.label = "main";
		render(heading({ id: "desktop-1", name: "Main" }));
		expect(addMenu("Main")).toBeTruthy();
	});

	it("is not offered in another window on the heading of a Space that is in its own window", () => {
		thisWindow.label = "main";
		render(heading(HELD));
		expect(screen.getByText("chat-a")).toBeTruthy();
		expect(addMenu("chat-a")).toBeNull();
	});

	it("is offered on that heading in the Space's own window", () => {
		thisWindow.label = "win-popout-held";
		render(heading(HELD));
		expect(addMenu("chat-a")).toBeTruthy();
	});
});
