// @vitest-environment jsdom

import {
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SafeMarkdown } from "@/components/common/SafeMarkdown";
import { t } from "@/lib/i18n";

const mocks = vi.hoisted(() => ({
	writeText: vi.fn(async (_text: string) => {}),
	showToast: vi.fn(),
	showErrorToast: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
	writeText: mocks.writeText,
}));

vi.mock("@/lib/toast", () => ({
	showToast: mocks.showToast,
	showErrorToast: mocks.showErrorToast,
}));

describe("SafeMarkdown", () => {
	afterEach(cleanup);

	it("renders GFM without executing or exposing raw HTML", () => {
		const rendered = render(
			<SafeMarkdown
				markdown={"# Result\n\n- one\n- two\n\n<script>bad()</script>"}
			/>,
		);
		expect(screen.getByRole("heading", { name: "Result" })).toBeTruthy();
		expect(screen.getAllByRole("listitem")).toHaveLength(2);
		expect(rendered.container.querySelector("script")).toBeNull();
		expect(screen.queryByText("<script>bad()</script>")).toBeNull();
	});

	// remark-gfm's links to e-mail addresses use a lookbehind, which WebKit
	// before Safari 16.4 refuses. The patched library goes on without it (#4964).
	it("finds the same e-mail addresses where the browser has no lookbehind", () => {
		const markdown = [
			"**Write** to a.b+c@example.com, (d@example.org) or -e@example.net.",
			"한f@example.com 한g-h@example.com /i@example.com x/j@example.com",
			"k@example.com1 l@example.com_ m@n@example.com 🚀o@example.com «p@example.com»",
		].join("\n\n");
		const addresses = () => {
			const found: string[] = [];
			const fileLinks = (href: string) => {
				if (href.startsWith("mailto:")) found.push(href);
				return null;
			};
			render(<SafeMarkdown markdown={markdown} fileLinks={fileLinks} />).unmount();
			return found;
		};
		const modern = addresses();
		expect(modern).toContain("mailto:a.b+c@example.com");
		const refused = vi.fn();
		vi.stubGlobal(
			"RegExp",
			new Proxy(RegExp, {
				construct(target, [pattern, flags], newTarget) {
					if (/\(\?<[=!]/.test(String(pattern))) {
						refused();
						throw new SyntaxError("invalid group specifier name");
					}
					return Reflect.construct(target, [pattern, flags], newTarget);
				},
			}),
		);
		try {
			expect(addresses()).toEqual(modern);
			expect(refused).toHaveBeenCalled();
		} finally {
			vi.unstubAllGlobals();
		}
	});

	// A table that scrolls keeps its columns' natural widths: each cell's
	// words sit in their own box (`.prose-cell`), and its alignment stays
	// the cell's (#3014).
	it("puts a table cell's words in a box of their own, aligned as asked", () => {
		const { container } = render(
			<SafeMarkdown markdown={"| Platform | Took |\n| --- | ---: |\n| macOS arm64 | 12 min |"} />,
		);
		const cells = [...container.querySelectorAll("th, td")] as HTMLElement[];
		expect(cells.map((cell) => cell.querySelector(":scope > .prose-cell")?.textContent)).toEqual([
			"Platform",
			"Took",
			"macOS arm64",
			"12 min",
		]);
		expect(cells[3].style.textAlign).toBe("right");
	});

	// line-breaking.css wraps a message by its own language where the
	// window's would wrap it wrong (#1521). Tests run in a Korean window.
	it("gives Japanese text its language in a Korean window, its UI the window's", () => {
		const japanese = render(
			<SafeMarkdown
				markdown={"設定画面を**直しました**。\n\n```\npnpm test\n```"}
			/>,
		);
		expect(japanese.container.firstElementChild?.getAttribute("lang")).toBe(
			"ja",
		);
		const [copy] = screen.getAllByRole("button", {
			name: t("common.copyCode"),
		});
		expect(copy.getAttribute("lang")).toBe("ko");
		cleanup();
		const korean = render(
			<SafeMarkdown markdown={"설정 화면을 고쳤습니다."} />,
		);
		expect(korean.container.firstElementChild?.hasAttribute("lang")).toBe(
			false,
		);
	});

	it("opens only explicit HTTP links through the supplied authority", () => {
		const onOpenExternal = vi.fn();
		render(
			<SafeMarkdown
				markdown={"[Docs](https://example.com) [Local](file:///tmp/a)"}
				onOpenExternal={onOpenExternal}
			/>,
		);
		fireEvent.click(screen.getByRole("button", { name: /Docs/ }));
		expect(onOpenExternal).toHaveBeenCalledWith("https://example.com");
		expect(screen.queryByRole("button", { name: /Local/ })).toBeNull();
	});

	it("lets a person select a link's text without opening it", () => {
		const open = vi.fn();
		render(
			<SafeMarkdown
				markdown="In [/srv/a.csv](/srv/a.csv) today"
				fileLinks={() => open}
			/>,
		);
		const words = screen.getByText("/srv/a.csv");
		// Browsers start no selection inside a control.
		expect(words.closest("button, [tabindex]")).toBeNull();
		fireEvent.mouseDown(words, { clientX: 10, clientY: 5 });
		fireEvent.click(words, { clientX: 90, clientY: 5, detail: 1 });
		expect(open).not.toHaveBeenCalled();

		fireEvent.mouseDown(words, { clientX: 40, clientY: 5 });
		fireEvent.click(words, { clientX: 41, clientY: 5, detail: 1 });
		expect(open).toHaveBeenCalledTimes(1);
	});

	it("opens a link once from its one control, named by its text", () => {
		const open = vi.fn();
		render(
			<SafeMarkdown
				markdown="[**the** report](/srv/a.csv)"
				fileLinks={() => open}
			/>,
		);
		fireEvent.click(screen.getByRole("button", { name: "the report" }));
		expect(open).toHaveBeenCalledTimes(1);
	});

	it("does not fetch remote images while rendering", () => {
		const onOpenExternal = vi.fn();
		const rendered = render(
			<SafeMarkdown
				markdown="![Preview](https://example.com/image.png)"
				onOpenExternal={onOpenExternal}
			/>,
		);
		expect(rendered.container.querySelector("img")).toBeNull();
		fireEvent.click(
			screen.getByRole("button", { name: t("common.openRemoteImage") }),
		);
		expect(onOpenExternal).toHaveBeenCalledWith(
			"https://example.com/image.png",
		);
	});

	it("gives a linked image one navigation action", () => {
		const onOpenExternal = vi.fn();
		const rendered = render(
			<SafeMarkdown
				markdown="[**![Preview](https://example.com/image.png)**](https://example.com/page)"
				onOpenExternal={onOpenExternal}
			/>,
		);
		const buttons = screen.getAllByRole("button");
		expect(buttons).toHaveLength(1);
		expect(rendered.container.querySelector("button button")).toBeNull();
		fireEvent.click(buttons[0]);
		expect(onOpenExternal).toHaveBeenCalledTimes(1);
		expect(onOpenExternal).toHaveBeenCalledWith(
			"https://example.com/image.png",
		);
	});

	it.each([
		{
			kind: "link",
			markdown: "[Docs](https://example.com/docs)",
			buttonName: "Docs",
			url: "https://example.com/docs",
		},
		{
			kind: "image",
			markdown: "![Preview](https://example.com/image.png)",
			buttonName: t("common.openRemoteImage"),
			url: "https://example.com/image.png",
		},
	])(
		"preserves the $kind action across 20 trailing updates",
		({ markdown, buttonName, url }) => {
			const onOpenExternal = vi.fn();
			const { rerender } = render(
				<SafeMarkdown
					markdown={`${markdown}\n\nUpdate 0`}
					onOpenExternal={onOpenExternal}
				/>,
			);
			let previous = screen.getByRole("button", { name: buttonName });
			let replacements = 0;
			for (let update = 1; update <= 20; update += 1) {
				rerender(
					<SafeMarkdown
						markdown={`${markdown}\n\nUpdate ${update}`}
						onOpenExternal={onOpenExternal}
					/>,
				);
				const current = screen.getByRole("button", { name: buttonName });
				if (current !== previous) replacements += 1;
				previous = current;
			}
			expect(replacements).toBe(0);
			expect(screen.getByText("Update 20")).toBeTruthy();
			expect(onOpenExternal).not.toHaveBeenCalled();
			fireEvent.click(previous);
			expect(onOpenExternal).toHaveBeenCalledExactlyOnceWith(url);
		},
	);

	it("uses the latest opener and disables actions when it is removed", () => {
		const markdown =
			"[Docs](https://example.com/docs)\n\n![Preview](https://example.com/image.png)";
		const firstOpener = vi.fn();
		const nextOpener = vi.fn();
		const { rerender, container } = render(
			<SafeMarkdown markdown={markdown} onOpenExternal={firstOpener} />,
		);
		rerender(<SafeMarkdown markdown={markdown} onOpenExternal={nextOpener} />);
		fireEvent.click(screen.getByRole("button", { name: "Docs" }));
		fireEvent.click(
			screen.getByRole("button", { name: t("common.openRemoteImage") }),
		);
		expect(firstOpener).not.toHaveBeenCalled();
		expect(nextOpener.mock.calls).toEqual([
			["https://example.com/docs"],
			["https://example.com/image.png"],
		]);
		rerender(<SafeMarkdown markdown={markdown} />);
		expect(screen.queryAllByRole("button")).toHaveLength(0);
		expect(container.querySelector("a, img")).toBeNull();
	});
});

describe("SafeMarkdown fenced code copy", () => {
	afterEach(() => {
		cleanup();
		mocks.writeText.mockReset();
		mocks.showToast.mockReset();
		mocks.showErrorToast.mockReset();
	});

	const copyButtons = () =>
		screen.queryAllByRole("button", { name: t("common.copyCode") });

	it("copies a long single-line command exactly and confirms in place", async () => {
		const command = `pnpm exec vitest run ${"src/components/common/".repeat(12)}SafeMarkdown.test.tsx --reporter verbose`;
		render(
			<SafeMarkdown markdown={`Run this:\n\n\`\`\`sh\n${command}\n\`\`\``} />,
		);
		const [button] = copyButtons();
		fireEvent.click(button);
		await waitFor(() =>
			expect(button.querySelector(".lucide-check")).not.toBeNull(),
		);
		expect(mocks.writeText).toHaveBeenCalledExactlyOnceWith(command);
		expect(mocks.showToast).not.toHaveBeenCalled();
		expect(mocks.showErrorToast).not.toHaveBeenCalled();
	});

	it("copies a multi-line block with its blank lines, each block its own text", () => {
		const script = "cd mobile\n\npnpm install\npnpm test";
		render(
			<SafeMarkdown
				markdown={`\`\`\`\n${script}\n\`\`\`\n\n- step\n\n  \`\`\`ts\n  const a = 1;\n  \`\`\``}
			/>,
		);
		const [first, second] = copyButtons();
		fireEvent.click(first);
		fireEvent.click(second);
		expect(mocks.writeText.mock.calls).toEqual([[script], ["const a = 1;"]]);
		expect(within(screen.getByRole("listitem")).getByRole("button")).toBe(
			second,
		);
	});

	it("gives inline code no copy button", () => {
		render(<SafeMarkdown markdown="Run `pnpm lint` before pushing." />);
		expect(screen.getByText("pnpm lint").tagName).toBe("CODE");
		expect(copyButtons()).toHaveLength(0);
	});

	it("shows the shared clipboard failure message when the write fails", async () => {
		mocks.writeText.mockRejectedValue(new Error("denied"));
		render(<SafeMarkdown markdown={"```\nls\n```"} />);
		const [button] = copyButtons();
		fireEvent.click(button);
		await waitFor(() =>
			expect(mocks.showErrorToast).toHaveBeenCalledExactlyOnceWith(
				t("common.copyToClipboardFailed"),
			),
		);
		expect(button.querySelector(".lucide-check")).toBeNull();
	});

	it("keeps the button and its confirmation while the message streams on", async () => {
		const fence = "```\nls -la\n```";
		const { rerender } = render(<SafeMarkdown markdown={fence} />);
		const [button] = copyButtons();
		fireEvent.click(button);
		await waitFor(() =>
			expect(button.querySelector(".lucide-check")).not.toBeNull(),
		);
		rerender(<SafeMarkdown markdown={`${fence}\n\nMore output`} />);
		expect(copyButtons()).toEqual([button]);
		expect(button.querySelector(".lucide-check")).not.toBeNull();
	});
});
