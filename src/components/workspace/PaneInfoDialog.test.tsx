// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it } from "vitest";
import { TooltipProvider } from "@/components/ui/tooltip";
import { PaneInfoDialog } from "@/components/workspace/PaneInfoDialog";
import { setLang } from "@/lib/i18n";
import { buildPaneInfoModel } from "@/lib/workspace/pane/paneInfo";

beforeEach(() => setLang("en"));
afterEach(cleanup);

const show = (reason: string) =>
	render(
		<TooltipProvider>
			<PaneInfoDialog
				open
				onOpenChange={() => {}}
				info={buildPaneInfoModel({
					paneId: "pane-1",
					component: "terminal",
					title: "Pane",
					pinned: false,
					executionLocation: { kind: "local" },
					paneHealth: { state: "error", reason, updatedAt: 1 },
				})}
			/>
		</TooltipProvider>,
	);

it("says a known reason in the hover's words, with the text it came as below", () => {
	show("transport_closed");
	expect(screen.getByText("The connection to the session closed.")).toBeTruthy();
	expect(screen.getByText("Details")).toBeTruthy();
	expect(screen.getByText("transport_closed")).toBeTruthy();
});

it("keeps a reason it has no words for as it came, once", () => {
	show("something_new: it broke");
	expect(screen.getAllByText("something_new: it broke")).toHaveLength(1);
	expect(screen.queryByText("Details")).toBeNull();
});
