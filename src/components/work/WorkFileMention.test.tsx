// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ComponentProps } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { TeamChannelsProvider } from "@/components/team/TeamChannelsContext";
import { TeamComposer } from "@/components/team/TeamComposer";
import { nativeDictation } from "@/lib/dictation/dictationProvider";
import { t } from "@/lib/i18n";
import type { NativeSearchFileContext } from "@/lib/search/nativeSearchCatalog";
import { draftAt, draftPlace, useComposerDrafts } from "@/lib/team/composerDrafts";
import { conversationKey, type TeamPrincipal } from "@/lib/team/teamModel";

type TeamChannelsSource = NonNullable<ComponentProps<typeof TeamChannelsProvider>["source"]>;

const mocks = vi.hoisted(() => ({
	runWorkspaceCommand: vi.fn(),
}));

vi.mock("@/lib/workspace/workspaceCommand", () => ({
	runWorkspaceCommand: mocks.runWorkspaceCommand,
}));

const ORG = "org-1";
const CONV_A = conversationKey(ORG, "conv-a");
const CONV_B = conversationKey(ORG, "conv-b");

const personAlice: TeamPrincipal = {
	id: "p-alice",
	kind: "person",
	name: "Alice",
	handle: "alice",
};

function makeSource(post = vi.fn(async () => ({ ok: true as const }))): TeamChannelsSource {
	return {
		snapshot: {
			organizations: [{ id: ORG, name: "Personal", status: "connected", answers: true }],
			viewer: "p-me",
			directory: new Map([
				["p-me", { id: "p-me", kind: "person", name: "Me", handle: "me" }],
				["p-alice", personAlice],
			]),
			conversations: new Map([
				[
					ORG,
					[
						{
							key: CONV_A,
							organization: ORG,
							conversation: { id: "conv-a", kind: "dm", name: "Worker" },
							granted: ["message.post"],
							unread: 0,
						},
						{
							key: CONV_B,
							organization: ORG,
							conversation: { id: "conv-b", kind: "dm", name: "Worker" },
							granted: ["message.post"],
							unread: 0,
						},
					],
				],
			]),
			members: new Map([
				[CONV_A, ["p-me", "p-alice"]],
				[CONV_B, ["p-me", "p-alice"]],
			]),
			messages: new Map([
				[CONV_A, []],
				[CONV_B, []],
			]),
			milestones: new Map(),
			unsent: new Map(),
			refused: new Map(),
			missing: new Map(),
			place: new Map(),
		} as unknown as TeamChannelsSource["snapshot"],
		actions: {
			post,
			show: () => () => {},
			closeRefused: vi.fn(),
			writeAnyway: vi.fn(),
			tryAllAgain: vi.fn(),
		} as unknown as TeamChannelsSource["actions"],
	};
}

function typeIn(textarea: HTMLTextAreaElement, value: string, caret = value.length) {
	textarea.focus();
	fireEvent.change(textarea, { target: { value } });
	textarea.setSelectionRange(caret, caret);
	fireEvent.select(textarea);
}

beforeEach(() => {
	vi.useFakeTimers();
	mocks.runWorkspaceCommand.mockReset();
	useComposerDrafts.setState({ drafts: new Map() });
});

afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
	vi.useRealTimers();
});

describe("Work direct conversation @ project file picker (#3326)", () => {
	const localContext: NativeSearchFileContext = {
		id: JSON.stringify(["local", "worker-1", "local", "", "/repo"]),
		label: "dure",
		root: "/repo",
		source: "local",
	};

	it.each(["before", "after"])("picks a file %s speech at the typed cursor and keeps it on Escape", async (side) => {
		let recording: number | null = null;
		vi.spyOn(nativeDictation, "available").mockReturnValue(true);
		vi.spyOn(nativeDictation, "start").mockImplementation(async (turn) => { recording = turn; });
		vi.spyOn(nativeDictation, "cancel").mockResolvedValue(undefined);
		vi.spyOn(nativeDictation, "status").mockImplementation(async () => ({
			model: "ready", modelBytes: 1, receivedBytes: 0, onGraphicsChip: true, downloadFailure: null,
			recording, ended: null, level: 0, words: recording ? { settled: "Check", provisional: "" } : null,
		}));
		mocks.runWorkspaceCommand.mockResolvedValue({ stdout: "src/index.ts\n", stderr: "", code: 0 });
		render(
			<TeamChannelsProvider source={makeSource()}>
				<TeamComposer conversation={CONV_A} granted={["message.post"]} placeholder="Message Worker" fileContext={localContext} />
			</TeamChannelsProvider>,
		);
		const box = screen.getByLabelText("Message Worker") as HTMLTextAreaElement;
		const before = side === "before";
		if (before) typeIn(box, "@index ");
		fireEvent.click(screen.getByRole("button", { name: t("agents.chat.dictation.start") }));
		await act(async () => vi.advanceTimersByTimeAsync(0));
		expect(box.value).toBe(before ? "@index Check" : "Check");
		if (before) {
			box.setSelectionRange(6, 6);
			fireEvent.select(box);
		} else typeIn(box, "Check @index");
		await act(async () => vi.advanceTimersByTimeAsync(150));
		expect(screen.getByRole("listbox").textContent).toContain("src/index.ts");
		fireEvent.keyDown(box, { key: "Enter" });
		expect(box.value.trim()).toBe(before ? "src/index.ts Check" : "Check src/index.ts");
		expect(box.selectionStart).toBe(before ? "src/index.ts".length : box.value.length);
		fireEvent.keyDown(box, { key: "Escape" });
		expect(box.value.trim()).toBe("src/index.ts");
	});

	it("does not scan on empty prompt, bare @, or email address", async () => {
		render(
			<TeamChannelsProvider source={makeSource()}>
				<TeamComposer
					conversation={CONV_A}
					granted={["message.post"]}
					placeholder="Message Worker"
					fileContext={localContext}
				/>
			</TeamChannelsProvider>,
		);
		const box = screen.getByLabelText("Message Worker") as HTMLTextAreaElement;
		typeIn(box, "");
		await act(async () => vi.advanceTimersByTime(300));
		typeIn(box, "@");
		await act(async () => vi.advanceTimersByTime(300));
		typeIn(box, "Contact alice@example.com");
		await act(async () => vi.advanceTimersByTime(300));
		expect(mocks.runWorkspaceCommand).not.toHaveBeenCalled();
		expect(screen.queryByRole("listbox")).toBeNull();
	});

	it("lists relative paths for identical basenames, inserts in place with keyboard, preserves text and attachments, and leaves Send to the person", async () => {
		const post = vi.fn(async () => ({ ok: true as const }));
		mocks.runWorkspaceCommand.mockResolvedValue({
			stdout: "src/components/index.ts\nsrc/lib/index.ts\n문서/한글 메모.md\n",
			stderr: "",
			code: 0,
		});
		useComposerDrafts.getState().change(draftPlace(CONV_A), () => ({
			files: [{ fileName: "shot.png", dataB64: "AA==", mediaType: "image/png", bytes: 2 }],
		}));

		render(
			<TeamChannelsProvider source={makeSource(post)}>
				<TeamComposer
					conversation={CONV_A}
					granted={["message.post"]}
					placeholder="Message Worker"
					fileContext={localContext}
				/>
			</TeamChannelsProvider>,
		);
		const box = screen.getByLabelText("Message Worker") as HTMLTextAreaElement;
		typeIn(box, "Compare @index please", 14);
		await act(async () => {
			await vi.advanceTimersByTimeAsync(150);
		});

		const listbox = screen.getByRole("listbox", { name: t("team.composer.filesLabel") });
		expect(listbox.textContent).toContain("src/lib/index.ts");
		expect(listbox.textContent).toContain("src/components/index.ts");

		// Move to second identical basename and pick with Enter; must not submit.
		fireEvent.keyDown(box, { key: "ArrowDown" });
		fireEvent.keyDown(box, { key: "Enter" });
		expect(box.value).toBe("Compare src/components/index.ts please");
		expect(post).not.toHaveBeenCalled();
		expect(draftAt(useComposerDrafts.getState(), draftPlace(CONV_A)).files).toHaveLength(1);
	});

	it("handles spaces and non-ASCII filenames, pointer pick, and Escape dismissal", async () => {
		mocks.runWorkspaceCommand.mockResolvedValue({
			stdout: "문서/한글 메모.md\n",
			stderr: "",
			code: 0,
		});
		render(
			<TeamChannelsProvider source={makeSource()}>
				<TeamComposer
					conversation={CONV_A}
					granted={["message.post"]}
					placeholder="Message Worker"
					fileContext={localContext}
				/>
			</TeamChannelsProvider>,
		);
		const box = screen.getByLabelText("Message Worker") as HTMLTextAreaElement;
		typeIn(box, "Check @메모");
		await act(async () => vi.advanceTimersByTime(150));
		expect(screen.getByRole("listbox", { name: t("team.composer.filesLabel") })).toBeTruthy();

		// Escape dismisses palette without clearing draft.
		fireEvent.keyDown(box, { key: "Escape" });
		expect(screen.queryByRole("listbox")).toBeNull();
		expect(box.value).toBe("Check @메모");

		// Typing again reopens and pointer click inserts quoted relative path.
		typeIn(box, "Check @한글");
		await act(async () => vi.advanceTimersByTime(150));
		fireEvent.click(screen.getByRole("option"));
		expect(box.value).toBe("Check `문서/한글 메모.md` ");
	});

	it("pauses scanning during IME composition and resumes after compositionEnd", async () => {
		mocks.runWorkspaceCommand.mockResolvedValue({
			stdout: "문서/한글.md\n",
			stderr: "",
			code: 0,
		});
		render(
			<TeamChannelsProvider source={makeSource()}>
				<TeamComposer
					conversation={CONV_A}
					granted={["message.post"]}
					placeholder="Message Worker"
					fileContext={localContext}
				/>
			</TeamChannelsProvider>,
		);
		const box = screen.getByLabelText("Message Worker") as HTMLTextAreaElement;
		fireEvent.compositionStart(box);
		typeIn(box, "@한");
		await act(async () => vi.advanceTimersByTime(250));
		expect(mocks.runWorkspaceCommand).not.toHaveBeenCalled();

		fireEvent.compositionEnd(box);
		await act(async () => vi.advanceTimersByTime(150));
		expect(mocks.runWorkspaceCommand).toHaveBeenCalledTimes(1);
		expect(screen.getByRole("listbox")).toBeTruthy();
	});

	it("discards a delayed SSH result after switching to another computer with an identical path", async () => {
		let resolveHostA!: (v: { stdout: string; stderr: string; code: number }) => void;
		mocks.runWorkspaceCommand.mockImplementationOnce(
			() => new Promise((resolve) => (resolveHostA = resolve)),
		);
		const hostAContext: NativeSearchFileContext = {
			id: JSON.stringify(["srv-a", "worker-1", "ssh", "host-a", "/srv/dure"]),
			label: "dure",
			root: "/srv/dure",
			source: "ssh",
			hostId: "host-a",
		};
		const hostBContext: NativeSearchFileContext = {
			id: JSON.stringify(["srv-b", "worker-1", "ssh", "host-b", "/srv/dure"]),
			label: "dure",
			root: "/srv/dure",
			source: "ssh",
			hostId: "host-b",
		};
		const source = makeSource();
		const view = render(
			<TeamChannelsProvider source={source}>
				<TeamComposer
					conversation={CONV_A}
					granted={["message.post"]}
					placeholder="Message Worker"
					fileContext={hostAContext}
				/>
			</TeamChannelsProvider>,
		);
		const box = screen.getByLabelText("Message Worker") as HTMLTextAreaElement;
		typeIn(box, "@secret");
		await act(async () => vi.advanceTimersByTime(150));
		expect(mocks.runWorkspaceCommand).toHaveBeenCalledWith(
			{ source: "ssh", hostId: "host-a" },
			expect.any(String),
		);

		// Switch to conversation on host-b before host-a answers.
		view.rerender(
			<TeamChannelsProvider source={source}>
				<TeamComposer
					conversation={CONV_B}
					granted={["message.post"]}
					placeholder="Message Worker"
					fileContext={hostBContext}
				/>
			</TeamChannelsProvider>,
		);
		await act(async () => {
			resolveHostA({ stdout: "host-a-only/secret.ts\n", stderr: "", code: 0 });
		});
		expect(screen.queryByRole("listbox")).toBeNull();
	});

	it("keeps people mentions in group conversations and ordinary writing when search fails", async () => {
		mocks.runWorkspaceCommand.mockRejectedValue(new Error("ssh unreachable"));
		const source = makeSource();
		const view = render(
			<TeamChannelsProvider source={source}>
				<TeamComposer
					conversation={CONV_A}
					granted={["message.post", "mention.person"]}
					placeholder="Message Team"
				/>
			</TeamChannelsProvider>,
		);
		const box = screen.getByLabelText("Message Team") as HTMLTextAreaElement;
		typeIn(box, "@ali");
		await act(async () => vi.advanceTimersByTime(150));
		expect(screen.getByRole("listbox", { name: t("team.composer.mentionsLabel") }).textContent).toContain("@alice");
		expect(mocks.runWorkspaceCommand).not.toHaveBeenCalled();

		// Unavailable search in direct conversation leaves writing unobstructed.
		view.rerender(
			<TeamChannelsProvider source={source}>
				<TeamComposer
					conversation={CONV_B}
					granted={["message.post"]}
					placeholder="Message Worker"
					fileContext={localContext}
				/>
			</TeamChannelsProvider>,
		);
		const directBox = screen.getByLabelText("Message Worker") as HTMLTextAreaElement;
		typeIn(directBox, "Please check @missing");
		await act(async () => vi.advanceTimersByTime(150));
		expect(screen.queryByRole("listbox")).toBeNull();
		expect(directBox.value).toBe("Please check @missing");
	});
});
