// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import {
	focusWorkListRow,
	workListIn,
	workListLevel,
	workListManagerRowKey,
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
			<div data-agent-row-key="unfocusable">Not a control</div>
			<details>
				<summary>Ended · 2</summary>
				<div><button data-agent-row-key="ended">Ended</button></div>
				<details open>
					<summary>Inner</summary>
					<button data-agent-row-key="ended-inner">Ended inner</button>
				</details>
			</details>
			<details open>
				<summary>Results today · 1</summary>
				<button data-agent-row-key="result">Result</button>
			</details>
		</div>
		<section data-work-column="worker">
			<button data-agent-row-key="worker">Worker card</button>
		</section>`;
	return workListIn(document);
}

const focused = () => document.activeElement?.textContent;

describe("focusWorkListRow", () => {
	it("focuses the first key the list shows", () => {
		const list = mount();
		expect(focusWorkListRow(list, ["folded-worker", "lead"])).toBe(true);
		expect(focused()).toBe("Lead");
	});

	it("focuses a row in an open fold", () => {
		const list = mount();
		expect(focusWorkListRow(list, ["result"])).toBe(true);
		expect(focused()).toBe("Result");
	});

	it("focuses the summary of the outermost fold that holds a row closed", () => {
		const list = mount();
		expect(focusWorkListRow(list, ["ended"])).toBe(true);
		expect(focused()).toBe("Ended · 2");
		document.body.focus();
		// An open fold inside a closed one is closed to the eye too.
		expect(focusWorkListRow(list, ["ended-inner"])).toBe(true);
		expect(focused()).toBe("Ended · 2");
	});

	it("moves on to the next key when a row cannot take focus", () => {
		const list = mount();
		expect(focusWorkListRow(list, ["unfocusable", "lead"])).toBe(true);
		expect(focused()).toBe("Lead");
		expect(focusWorkListRow(list, ["unfocusable"])).toBe(false);
	});

	it("leaves focus alone when the list holds none of the keys", () => {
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

describe("workListManagerRowKey", () => {
	it("names a lead's row, or the row whose chevron an event came from, never a copy without one", () => {
		document.body.innerHTML = `
			<div data-slot="work-list">
				<ul><li><button data-agent-row-key="lead">Needs-you copy</button></li></ul>
				<ul><li><div>
					<button data-agent-row-key="lead"><span>Lead</span></button>
					<button data-slot="agent-row-managed-toggle">›</button>
				</div></li></ul>
			</div>`;
		const [copy, row] = Array.from(
			document.querySelectorAll('[data-agent-row-key="lead"]'),
		);
		const chevron = document.querySelector(
			'[data-slot="agent-row-managed-toggle"]',
		);
		expect(workListManagerRowKey(copy)).toBeUndefined();
		expect(workListManagerRowKey(row.querySelector("span"))).toBe("lead");
		expect(workListManagerRowKey(chevron)).toBe("lead");
		// Arrows from the chevron start at its row.
		expect(workListRowKey(chevron)).toBe("lead");
		expect(workListManagerRowKey(document.body)).toBeUndefined();
	});
});

describe("workListLevel", () => {
	it("reads the level of the line that holds an element, 0 outside any", () => {
		document.body.innerHTML = `
			<ul data-slot="work-list">
				<li data-work-list-level="0"><button data-agent-row-key="lead">Lead</button></li>
				<li data-work-list-level="2"><button data-agent-row-key="deep"><span>Deep</span></button></li>
			</ul>`;
		expect(workListLevel(document.querySelector("span") as Element)).toBe(2);
		expect(
			workListLevel(document.querySelector('[data-agent-row-key="lead"]') as Element),
		).toBe(0);
		expect(workListLevel(document.body)).toBe(0);
	});
});
