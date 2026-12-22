import { afterEach, describe, expect, it, vi } from "vitest";
import { agentChatDraftKey } from "@/lib/agents/chat/agentChatDraftStoreSlice";
import {
	type QuickPromptPort,
	quickPromptDraft,
	quickPromptDraftAt,
	quickPromptFilesToAdd,
	useQuickPrompt,
} from "@/lib/quickMessage/quickMessagePrompt";

const DRAFT = { agentId: "agent-codex", backendProfileId: "local", interactionSessionId: "native:agent-codex" };
const codex = { agentId: "agent-codex", sessionId: "session-codex", draft: DRAFT, read: "read-1", files: true };
const port = (row: string, more: Partial<QuickPromptPort> = {}): QuickPromptPort => ({
	row,
	sending: false,
	submit: vi.fn(async () => undefined),
	edited: vi.fn(),
	...more,
});

afterEach(() => {
	useQuickPrompt.setState(useQuickPrompt.getInitialState(), true);
});

describe("useQuickPrompt", () => {
	it("keeps a composer only for the recipient wanted now", () => {
		const prompt = useQuickPrompt.getState();
		prompt.hand(port("local\ncodex"));
		expect(useQuickPrompt.getState().port).toBeUndefined();

		prompt.want({ ...codex, row: "local\ncodex" });
		const handed = port("local\ncodex");
		prompt.hand(handed);
		expect(useQuickPrompt.getState().port).toBe(handed);
		// The same one wanted again keeps what its composer said.
		prompt.want({ ...codex, row: "local\ncodex", read: "read-2" });
		expect(useQuickPrompt.getState().port).toBe(handed);

		// Another's composer is not this one's.
		prompt.want({ ...codex, agentId: "agent-pi", row: "local\npi" });
		expect(useQuickPrompt.getState().port).toBeUndefined();
		prompt.hand(handed);
		expect(useQuickPrompt.getState().port).toBeUndefined();
		prompt.want(undefined);
		expect(useQuickPrompt.getState().wanted).toBeUndefined();
	});

	it("remembers at which read a recipient showed no composer", () => {
		const heard = vi.fn();
		const stop = useQuickPrompt.subscribe(heard);
		useQuickPrompt.getState().refuse("local\ncodex", "read-1");
		useQuickPrompt.getState().refuse("local\ncodex", "read-1");
		expect(heard).toHaveBeenCalledOnce();
		expect(useQuickPrompt.getState().none).toEqual({ "local\ncodex": "read-1" });
		stop();
	});
});

describe("quickPromptDraft", () => {
	const file = { fileName: "shot.png", dataB64: "dGVzdA==" };
	const draft = { text: "Ship it", attachments: [file] };

	it("is the composer's draft where the app keeps it, empty where it keeps none", () => {
		expect(quickPromptDraftAt({ [DRAFT.agentId]: { [agentChatDraftKey(DRAFT)]: draft } }, DRAFT)).toBe(draft);
		expect(quickPromptDraftAt({}, DRAFT)).toEqual({ text: "", attachments: [] });
	});

	it("shows the words and the files by id, without their bytes, and says nothing of Send until the composer does: a Send asked for meanwhile waits for its word", () => {
		const shown = { body: "Ship it", files: [{ id: "file-1", fileName: "shot.png", mediaType: "", bytes: 4 }], sending: false };
		expect(quickPromptDraft(draft, { fileId: () => "file-1", port: undefined })).toEqual(shown);
		// Nor while it runs and has not read the conversation yet.
		const reading = port("local\ncodex", { held: "", unread: true });
		expect(quickPromptDraft(draft, { fileId: () => "file-1", port: reading })).toEqual(shown);
	});

	it("says what the composer says: Send open, or why not, a send on its way, and what failed", () => {
		const shown = (more: Partial<QuickPromptPort>) =>
			quickPromptDraft({ text: "Ship it", attachments: [] }, { fileId: () => "", port: port("local\ncodex", more) });
		expect(shown({})).toEqual({ body: "Ship it", files: [], sending: false });
		expect(shown({ held: "The agent is working." }).held).toBe("The agent is working.");
		expect(shown({ held: "", sending: true })).toMatchObject({ held: "", sending: true });
		expect(shown({ failure: { message: "Not sent." } }).failure).toEqual({ message: "Not sent." });
	});
});

describe("quickPromptFilesToAdd", () => {
	const added = (id: string, fileName: string) => ({ id, fileName, mediaType: "text/plain", bytes: 4, dataB64: "dGVzdA==" });

	it("takes the box's files as the composer keeps them, named by the box's ids, a taken name told apart", () => {
		const current = [{ fileName: "a.txt", dataB64: "dGVzdA==" }];
		const { files, named } = quickPromptFilesToAdd(current, [added("box:1:0", "a.txt"), added("box:1:1", "b.txt")], () => "file-1");
		expect(files).toEqual([
			{ fileName: "a-2.txt", dataB64: "dGVzdA==" },
			{ fileName: "b.txt", dataB64: "dGVzdA==" },
		]);
		expect(named).toEqual([
			[files[0], "box:1:0"],
			[files[1], "box:1:1"],
		]);
	});

	it("refuses more files than one prompt takes", () => {
		const many = Array.from({ length: 6 }, (_, at) => added(`box:1:${at}`, `${at}.txt`));
		expect(() => quickPromptFilesToAdd([], many, () => "")).toThrow();
	});
});
