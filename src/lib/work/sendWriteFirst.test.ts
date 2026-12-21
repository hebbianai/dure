import { afterEach, describe, expect, it, vi } from "vitest";
import { draftAt, useComposerDrafts } from "@/lib/team/composerDrafts";
import type { TeamClient } from "@/lib/team/client/teamClient";
import { sendWriteFirstDraft, writeFirstPlace } from "@/lib/work/sendWriteFirst";

const place = writeFirstPlace("local", "agent-1");
const draft = () => draftAt(useComposerDrafts.getState(), place);

/** A backend whose post is answered when the test says. */
function backend() {
	const answers: ((reply: unknown) => void)[] = [];
	const command = vi.fn(() => new Promise((resolve) => answers.push(resolve)));
	const client = { command } as unknown as TeamClient;
	return {
		command,
		answer: (reply: unknown) => answers.shift()?.(reply),
		list: {
			openWith: vi.fn(async () => ({ organization: "org-1", conversation: "cnv-1", principal: "prn-agent" })),
			workspaceOf: () => ({ organization: "org-1", person: "prn-me", client }) as never,
		},
	};
}

afterEach(() => {
	useComposerDrafts.setState(useComposerDrafts.getInitialState());
});

describe("sendWriteFirstDraft", () => {
	it("keeps the first words where Work's box keeps them", () => {
		expect(writeFirstPlace("server-1", "agent-agy")).toBe("first:server-1\nagent-agy");
	});

	it("writes once while the first Send waits for its answer, then clears the words", async () => {
		useComposerDrafts.getState().change(place, () => ({ body: "Hello", notice: { reason: "denied" } }));
		const { command, answer, list } = backend();
		const first = sendWriteFirstDraft(place, { profile: "local", agentId: "agent-1" }, list);
		expect(draft()).toMatchObject({ sending: true });
		expect(draft().notice).toBeUndefined();
		expect(await sendWriteFirstDraft(place, { profile: "local", agentId: "agent-1" }, list)).toBeUndefined();
		await vi.waitFor(() => expect(command).toHaveBeenCalledOnce());
		answer({ reply: "posted" });
		expect(await first).toEqual({ taken: true, kept: false });
		expect(list.openWith).toHaveBeenCalledOnce();
		expect(draft()).toMatchObject({ body: "", sending: false });
	});

	it("keeps the words of a refused first send, with why", async () => {
		useComposerDrafts.getState().change(place, () => ({ body: "Hello" }));
		const { answer, list, command } = backend();
		const sent = sendWriteFirstDraft(place, { profile: "local", agentId: "agent-1" }, list);
		await vi.waitFor(() => expect(command).toHaveBeenCalledOnce());
		answer({ refused: { reason: "frozen" } });
		expect(await sent).toEqual({ taken: false, kept: false });
		expect(draft()).toMatchObject({ body: "Hello", sending: false, notice: { reason: "frozen" } });
	});

	it("sends no blank words", async () => {
		useComposerDrafts.getState().change(place, () => ({ body: "  " }));
		const { list } = backend();
		expect(await sendWriteFirstDraft(place, { profile: "local", agentId: "agent-1" }, list)).toBeUndefined();
		expect(list.openWith).not.toHaveBeenCalled();
	});
});
