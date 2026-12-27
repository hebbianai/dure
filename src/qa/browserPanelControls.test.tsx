// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";
import { createBrowserPanelControls } from "./browserPanelControls";

afterEach(cleanup);

it("reports a disabled browser action as unavailable until it can be clicked", () => {
	const key = "panels.browser.reconnect";
	const onClick = vi.fn();
	const { container, rerender } = render(
		<IconButton title={t(key)} disabled onClick={onClick} />,
	);
	const { click } = createBrowserPanelControls(container);
	expect(() => click(key)).toThrow("Unavailable control");
	rerender(<IconButton title={t(key)} disabled showTooltip={false} onClick={onClick} />);
	expect(() => click(key)).toThrow("Unavailable control");
	expect(onClick).not.toHaveBeenCalled();
	rerender(<IconButton title={t(key)} onClick={onClick} />);
	click(key);
	expect(onClick).toHaveBeenCalledOnce();
});
