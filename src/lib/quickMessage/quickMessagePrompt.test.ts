import { afterEach, describe, expect, it, vi } from "vitest";
import { agentChatDraftKey } from "@/lib/agents/chat/agentChatDraftStoreSlice";
import type { Agent } from "@/types";
import {
	type QuickPromptPort,
	quickChatPromptAgent,
	quickPromptDraft,
	quickPromptDraftAt,
	quickPromptFilesToAdd,
	quickPromptUnavailable,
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

	it("lets go of the composer an agent had before it became a Chat agent", () => {
		const prompt = useQuickPrompt.getState();
		prompt.want({ ...codex, row: "local\ncodex" });
		prompt.hand(port("local\ncodex"));
		// The same row, agent and session, with another composer now.
		prompt.want({ ...codex, row: "local\ncodex", chat: true });
		expect(useQuickPrompt.getState().port).toBeUndefined();
		expect(useQuickPrompt.getState().wanted?.chat).toBe(true);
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

	it("says what only Dure can do, with Send as the composer says: on, or off", () => {
		const shown = (more: Partial<QuickPromptPort>, lost = false) =>
			quickPromptDraft({ text: "Go on", attachments: [] }, { fileId: () => "", port: port("local\nclaude", more), lost });
		expect(shown({ inDure: "Permission required" })).toEqual({
			body: "Go on",
			files: [],
			sending: false,
			inDure: "Permission required",
		});
		expect(shown({ held: "", inDure: "This session ended." })).toMatchObject({ held: "", inDure: "This session ended." });
		// Not before the composer says anything, nor of one the box lost: what
		// it said of Dure then is not what holds Send now.
		expect(shown({ held: "", unread: true, inDure: "Permission required" })).not.toHaveProperty("inDure");
		expect(shown({ held: "", unread: true, inDure: "Permission required" }, true)).toEqual({
			body: "Go on",
			files: [],
			sending: false,
			held: quickPromptUnavailable(),
		});
		expect(shown({ inDure: "" })).not.toHaveProperty("inDure");
	});

	it("says which words Send is held for, where the composer holds it for the words alone, and nothing of words otherwise", () => {
		const shown = (more: Partial<QuickPromptPort>, lost = false) =>
			quickPromptDraft({ text: "/clear", attachments: [] }, { fileId: () => "", port: port("local\nclaude", more), lost });
		expect(shown({ held: "", heldForWords: "/clear", inDure: "/clear runs in Dure" })).toEqual({
			body: "/clear",
			files: [],
			sending: false,
			held: "",
			heldForWords: "/clear",
			inDure: "/clear runs in Dure",
		});
		// Of no hold, of one the composer has not said yet, or of one the box
		// lost, no words are named.
		expect(shown({ heldForWords: "/clear" })).not.toHaveProperty("heldForWords");
		expect(shown({ held: "", unread: true, heldForWords: "/clear" })).not.toHaveProperty("heldForWords");
		expect(shown({ held: "", heldForWords: "/clear" }, true)).not.toHaveProperty("heldForWords");
	});
});

describe("quickChatPromptAgent", () => {
	it("is the Chat agent with the draft its Chat composer keeps", () => {
		const agent = { id: "agent-claude", sessionId: "session-claude" } as Agent;
		const profile = {
			schemaVersion: 1 as const,
			kind: "structured_protocol" as const,
			backendProfileId: "local",
			interactionSessionId: "interaction-claude",
		};
		expect(quickChatPromptAgent(agent, profile, true)).toEqual({
			agentId: "agent-claude",
			sessionId: "session-claude",
			draft: { agentId: "agent-claude", backendProfileId: "local", interactionSessionId: "interaction-claude" },
			read: "",
			files: true,
			chat: true,
		});
		expect(quickChatPromptAgent(agent, profile, false).files).toBe(false);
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
