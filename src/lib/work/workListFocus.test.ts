// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import {
	focusWorkListRow,
	workListIn,
	workListRowKey,
} from "@/lib/work/workListFocus";

afterEach(() => {
	document.body.replaceChildren();
});

function mount() {
	document.body.innerHTML = `
		<div data-slot="work-list">
			<button data-agent-row-key="lead">Lead</button>
			<button data-agent-row-key="shell:ws:s"><span>Shell</span></button>
		</div>
		<section data-work-column="worker">
			<button data-agent-row-key="worker">Worker card</button>
		</section>`;
	return workListIn(document);
}

describe("focusWorkListRow", () => {
	it("focuses the first key the list shows", () => {
		const list = mount();
		expect(focusWorkListRow(list, ["folded-worker", "lead"])).toBe(true);
		expect(document.activeElement?.textContent).toBe("Lead");
	});

	it("leaves focus alone when the list shows none of the keys", () => {
		const list = mount();
		// The worker's card stands in its column, not in the list.
		expect(focusWorkListRow(list, ["worker"])).toBe(false);
		expect(document.activeElement).toBe(document.body);
		expect(focusWorkListRow(null, ["lead"])).toBe(false);
	});
});

describe("workListRowKey", () => {
	it("names the row an event came from", () => {
		mount();
		const label = document.querySelector("span");
		expect(workListRowKey(label)).toBe("shell:ws:s");
		expect(workListRowKey(document.body)).toBeUndefined();
		expect(workListRowKey(null)).toBeUndefined();
	});
});
