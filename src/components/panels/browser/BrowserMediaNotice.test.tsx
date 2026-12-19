// @vitest-environment jsdom
import { render } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { BrowserMediaNotice } from "./BrowserMediaNotice";

vi.mock("@/lib/i18n", () => ({ t: (key: string) => key }));

it("reports a media failure quietly and removes it when the current document recovers", () => {
	const view = render(<BrowserMediaNotice />);
	expect(view.queryByRole("status")).toBeNull();
	view.rerender(<BrowserMediaNotice media={{ failures: ["unsupported"] }} />);
	expect(view.getByRole("status").textContent).toBe(
		"panels.browser.mediaUnsupported",
	);
	expect(view.queryByRole("alert")).toBeNull();
	view.rerender(<BrowserMediaNotice media={{ failures: [] }} />);
	expect(view.queryByRole("status")).toBeNull();
	view.unmount();
});
