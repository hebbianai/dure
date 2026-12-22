import { describe, expect, it, vi } from "vitest";
import { NativeAgentChatOwnedStates } from "@/lib/agents/chat/nativeAgentChatOwned";
import type { NativeAgentChatPendingPrompt } from "@/lib/agents/chat/nativeAgentChat";

const prompt = (text: string) => ({ text }) as NativeAgentChatPendingPrompt;

describe("NativeAgentChatOwnedStates", () => {
	it("shows every surface of one owner what one of them wrote", () => {
		const states = new NativeAgentChatOwnedStates();
		const heard = vi.fn();
		states.subscribe(heard);
		const pane = states.hold("owner");
		const work = states.hold("owner");
		const sent = [prompt("ship it")];

		pane.set({ sent, sending: true });

		expect(states.read("owner")).toEqual({ sent, sending: true });
		expect(heard).toHaveBeenCalledTimes(1);
		// One surface going leaves it with the other.
		pane.release();
		expect(states.read("owner").sent).toBe(sent);
		work.set({ sending: undefined });
		expect(states.read("owner").sending).toBeUndefined();
	});

	it("keeps one owner's state from another's", () => {
		const states = new NativeAgentChatOwnedStates();
		states.hold("first").set({ sending: true });
		states.hold("second");

		expect(states.read("second")).toEqual({});
	});

	it("starts a new owner empty once the last surface let go", () => {
		const states = new NativeAgentChatOwnedStates();
		const first = states.hold("owner");
		first.set({ sent: [prompt("one")] });
		first.release();
		expect(states.read("owner")).toEqual({});

		states.hold("owner");

		expect(states.read("owner")).toEqual({});
	});

	it("drops a late write of an owner nobody holds, also once its key is held again", () => {
		const states = new NativeAgentChatOwnedStates();
		const earlier = states.hold("owner");
		earlier.release();
		const heard = vi.fn();
		states.subscribe(heard);
		earlier.set({ sending: true });
		expect(states.read("owner")).toEqual({});

		const later = states.hold("owner");
		earlier.set({ sent: [prompt("late")] });

		expect(states.read("owner")).toEqual({});
		// What was dropped is told to nobody.
		expect(heard).not.toHaveBeenCalled();
		later.set({ sending: true });
		expect(states.read("owner")).toEqual({ sending: true });
	});

	it("takes a late write of a surface that let go while another still holds the owner", () => {
		const states = new NativeAgentChatOwnedStates();
		const box = states.hold("owner");
		states.hold("owner");
		box.set({ sending: true });
		box.release();

		// Its send lands after it closed: the others must not keep waiting.
		box.set({ sending: undefined, sent: [prompt("sent")] });

		expect(states.read("owner").sending).toBeUndefined();
		expect(states.read("owner").sent).toHaveLength(1);
	});

	it("tells nobody of a write that changes nothing, and lets go once", () => {
		const states = new NativeAgentChatOwnedStates();
		const one = states.hold("owner");
		const two = states.hold("owner");
		one.set({ sending: true });
		const heard = vi.fn();
		states.subscribe(heard);

		one.set({ sending: true });
		one.release();
		one.release();

		expect(heard).not.toHaveBeenCalled();
		expect(states.read("owner")).toEqual({ sending: true });
		two.release();
		expect(states.read("owner")).toEqual({});
	});
});
