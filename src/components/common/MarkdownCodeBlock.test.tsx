// @vitest-environment jsdom

import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import Markdown from "react-markdown";
import rehypeHighlight from "rehype-highlight";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MarkdownCodeBlock } from "@/components/common/MarkdownCodeBlock";
import { t } from "@/lib/i18n";

const mocks = vi.hoisted(() => ({
	writeText: vi.fn(async (_text: string) => {}),
}));

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
	writeText: mocks.writeText,
}));

afterEach(() => {
	cleanup();
	mocks.writeText.mockReset();
});

describe("MarkdownCodeBlock", () => {
	it("copies syntax-highlighted code as the plain source", () => {
		const source = 'const greeting = "hi";\nconsole.log(greeting);';
		const { container } = render(
			<Markdown
				rehypePlugins={[rehypeHighlight]}
				components={{ pre: MarkdownCodeBlock }}
			>
				{`\`\`\`ts\n${source}\n\`\`\``}
			</Markdown>,
		);
		expect(container.querySelector("pre .hljs-keyword")).not.toBeNull();
		fireEvent.click(screen.getByRole("button", { name: t("common.copyCode") }));
		expect(mocks.writeText).toHaveBeenCalledExactlyOnceWith(source);
	});

	it("keeps the button outside the scrolling block", () => {
		const { container } = render(
			<Markdown components={{ pre: MarkdownCodeBlock }}>
				{"```\nls\n```"}
			</Markdown>,
		);
		const button = screen.getByRole("button", { name: t("common.copyCode") });
		expect(container.querySelector("pre")?.contains(button)).toBe(false);
		expect(button.parentElement).toBe(
			container.querySelector("pre")?.parentElement,
		);
	});
});
