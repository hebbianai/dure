import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

const place = { organization: "org-personal", conversation: "cnv-agent" };

beforeEach(() => {
	vi.useFakeTimers();
	useWorkConversationStore.setState({ selected: null, opening: null });
});
afterEach(() => vi.useRealTimers());

it("selects the app column until another Work row opens or the last request ends", () => {
	const store = useWorkConversationStore.getState;
	store().select("local\nreader");
	store().showAppRequests(["one", "two"]);
	expect(store()).toMatchObject({ selected: null, columns: [], appRequests: ["one", "two"] });
	store().select("local\nnext");
	expect(store().appRequests).toEqual([]);
	store().showAppRequests(["two"]);
	store().open(place);
	expect(store().appRequests).toEqual([]);
	store().showAppRequests(["two"]);
	store().leaveAppRequests();
	expect(store()).toMatchObject({ selected: null, columns: [], appRequests: [], opening: null });
});

describe("a Work conversation asked for by place (#3105)", () => {
	it("is fresh for a while, then waits only for a list that is still read", () => {
		useWorkConversationStore.getState().open(place);
		expect(useWorkConversationStore.getState().opening).toEqual({ ...place, fresh: true });
		vi.advanceTimersByTime(9_999);
		expect(useWorkConversationStore.getState().opening?.fresh).toBe(true);
		vi.advanceTimersByTime(1);
		expect(useWorkConversationStore.getState().opening).toEqual({ ...place, fresh: false });
	});

	it("ends when a row is chosen, and a later ask is fresh on its own clock", () => {
		useWorkConversationStore.getState().open(place);
		useWorkConversationStore.getState().select("local\nagent");
		expect(useWorkConversationStore.getState()).toMatchObject({ selected: "local\nagent", opening: null });
		vi.advanceTimersByTime(6_000);
		useWorkConversationStore.getState().open(place);
		vi.advanceTimersByTime(6_000);
		// The first ask's clock ran out, not this one's.
		expect(useWorkConversationStore.getState().opening?.fresh).toBe(true);
	});
});

it("keeps a request to write to this row only until another is chosen", () => {
	const store = () => useWorkConversationStore.getState();
	store().requestComposer("local\nfinch");
	expect(store().selected).toBe("local\nfinch");
	store().composerFocused("server\nfinch");
	expect(store().compose).toBe("local\nfinch");
	store().select("local\norbit");
	expect(store().compose).toBeNull();
});

describe("a found message the person opened (#3270)", () => {
	const match = { row: "local\na", conversation: "local dm-a", seq: 3 };
	const store = () => useWorkConversationStore.getState();

	it("shows as picked while its row is the selected one, and not again after another was", () => {
		store().selectMatch(match);
		expect(store()).toMatchObject({ selected: match.row, match });
		store().select(match.row);
		expect(store().match).toEqual(match);
		store().select("local\nb");
		store().select(match.row);
		expect(store().match).toBeNull();
		// Another conversation taken from this one's history, and back.
		store().selectMatch(match);
		store().replace(match.row, "local\nb");
		store().replace("local\nb", match.row);
		expect(store()).toMatchObject({ selected: match.row, match: null });
	});
});
