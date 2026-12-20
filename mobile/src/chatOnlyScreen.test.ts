import { beforeEach, describe, expect, it, vi } from "vitest";
import type { RecentListRow } from "@/lib/team/recentConversations";
import { createChatOnlyScreens } from "./chatOnlyScreen";
import type { TalkController } from "./talkView";

const made = vi.hoisted(() => ({ views: [] as { row: string; view: TalkController; end: () => void }[], sends: false }));
vi.mock("./talkView", () => ({
	createTalkView: ({ row }: { row: { conversation: string } }) => {
		let end = () => {};
		const sent = made.sends ? new Promise<void>((resolve) => (end = resolve)) : undefined;
		const view = { mount: vi.fn(), setVisible: vi.fn(), told: vi.fn(), sent: () => sent, putBack: vi.fn(), dispose: vi.fn() };
		made.views.push({ row: row.conversation, view, end: () => end() });
		return view;
	},
}));

const talk = (conversation: string) => ({
	talk: {
		key: JSON.stringify(["hub-1", conversation]),
		source: { id: "hub-1", label: "Laptop" },
		row: { conversation, kind: "dm", with: [], unread: 0, asking: 0, lastReadSeq: 0 },
	} as unknown as RecentListRow,
});

describe("the conversation on screen", () => {
	const open = () =>
		createChatOnlyScreens({ copyText: async () => true, openLink: vi.fn(), holdBack: vi.fn(), agent: () => ({}), talking: vi.fn() });
	const show = (screens: ReturnType<typeof open>, conversation: string) => {
		screens.render(talk(conversation), vi.fn());
		screens.sync(talk(conversation));
	};

	beforeEach(() => {
		made.views = [];
		made.sends = false;
	});

	it("is let go when it is left", () => {
		const screens = open();
		show(screens, "cnv-1");
		screens.sync(undefined);
		expect(made.views[0]!.view.dispose).toHaveBeenCalledOnce();
	});

	it("goes on when it is left with an answer on its way, and is let go after that", async () => {
		made.sends = true;
		const screens = open();
		show(screens, "cnv-1");
		show(screens, "cnv-2");
		const [first] = made.views;
		expect(first!.view.setVisible).toHaveBeenLastCalledWith(false);
		expect(first!.view.dispose).not.toHaveBeenCalled();
		first!.end();
		await vi.waitFor(() => expect(first!.view.dispose).toHaveBeenCalledOnce());
	});

	it("shows the same one when it is opened again meanwhile", async () => {
		made.sends = true;
		const screens = open();
		show(screens, "cnv-1");
		screens.sync(undefined);
		show(screens, "cnv-1");
		expect(made.views).toHaveLength(1);
		const [only] = made.views;
		expect(only!.view.setVisible).toHaveBeenLastCalledWith(true);
		only!.end();
		await new Promise((resolve) => setTimeout(resolve));
		expect(only!.view.dispose).not.toHaveBeenCalled();
	});

	it("takes an answer put back into its field, also while it is left and sends, and ends with the screens", () => {
		made.sends = true;
		const screens = open();
		show(screens, "cnv-1");
		const [only] = made.views;
		screens.putBack("hub-1", "cnv-1", { text: "B." });
		screens.sync(undefined);
		screens.putBack("hub-1", "cnv-1", { text: "C." });
		expect(vi.mocked(only!.view.putBack).mock.calls).toEqual([[{ text: "B." }], [{ text: "C." }]]);
		expect(only!.view.dispose).not.toHaveBeenCalled();
		// One that isn't open finds it in what is kept of its field.
		screens.putBack("hub-1", "cnv-2", { text: "D." });
		expect(localStorage.getItem("dure.phone.personal.drafts.v1")).toContain("D.");
		screens.dispose();
		expect(only!.view.dispose).toHaveBeenCalledOnce();
	});
});
