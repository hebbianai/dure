// @vitest-environment jsdom
import { fireEvent, render } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { t } from "@/lib/i18n";
import { BrowserMediaNotice } from "./BrowserMediaNotice";

const opened = vi.hoisted(() => vi.fn());
const local = { source: "local" } as const;
vi.mock("@/lib/platform/externalOpen", () => ({ openExternalUrl: opened }));

it("tells the person quietly, opens the page in their browser and leaves once the page recovers", () => {
	const page = "https://example.test/watch";
	const view = render(<BrowserMediaNotice url={page} backend={local} />);
	expect(view.queryByRole("status")).toBeNull();
	view.rerender(
		<BrowserMediaNotice
			media={{ unplayable: true, sound: false }}
			url={page}
			backend={local}
		/>,
	);
	const notice = view.getByRole("status");
	expect(notice.textContent).toContain(t("panels.browser.mediaUnplayable"));
	expect(view.queryByRole("alert")).toBeNull();
	fireEvent.click(
		view.getByRole("button", { name: t("panels.browser.openInYourBrowser") }),
	);
	expect(opened).toHaveBeenCalledWith(page);
	view.rerender(
		<BrowserMediaNotice
			media={{ unplayable: false, sound: true }}
			url="about:blank"
			backend={local}
		/>,
	);
	expect(view.getByRole("status").textContent).toBe(
		t("panels.browser.mediaNoSound"),
	);
	expect(view.queryByRole("button")).toBeNull();
	view.rerender(
		<BrowserMediaNotice
			media={{ unplayable: false, sound: false }}
			url={page}
			backend={local}
		/>,
	);
	expect(view.queryByRole("status")).toBeNull();
});
