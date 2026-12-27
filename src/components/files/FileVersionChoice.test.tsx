// @vitest-environment jsdom

import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeAll, expect, it, vi } from "vitest";
import { codeEditorModule } from "@/components/editor/codeEditorModule";
import { FileVersionChoice } from "@/components/files/FileVersionChoice";
import { t } from "@/lib/i18n";

// jsdom does no layout; CodeMirror measures text ranges when it scrolls.
beforeAll(() => {
	Range.prototype.getClientRects = () =>
		Object.assign([], { item: () => null }) as unknown as DOMRectList;
	Range.prototype.getBoundingClientRect = () => new DOMRect();
});
// The editor loads in seconds on a busy machine, longer than a test waits.
beforeAll(async () => {
	await codeEditorModule.preload();
}, 60_000);
afterEach(cleanup);

it("marks the lines that differ in both versions", async () => {
	render(
		<FileVersionChoice
			fileName="notes.txt"
			disk={"same\ntheirs\nsame too\nadded there"}
			edit={"my note\nsame\nmine\nsame too"}
			onUseDisk={vi.fn()}
			onKeepEdit={vi.fn()}
		/>,
	);
	const marked = (title: string, mark: string) =>
		[...within(screen.getByRole("region", { name: title })).getByRole("textbox").querySelectorAll(mark)].map(
			(line) => line.textContent,
		);
	await waitFor(() => {
		expect(marked(t("panels.fileViewer.diskVersion"), ".cm-diffline-del")).toEqual(["theirs", "added there"]);
		expect(marked(t("panels.fileViewer.editVersion"), ".cm-diffline-add")).toEqual(["my note", "mine"]);
	});
});
