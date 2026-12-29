// @vitest-environment jsdom

import { afterEach, expect, it } from "vitest";
import { rememberRowPosition } from "./rememberRowPosition";

afterEach(() => document.body.replaceChildren());

it("avoids a pixel of drift when WebKit truncates fractional scroll positions", () => {
	const scroll = document.createElement("div");
	const row = document.createElement("div");
	document.body.append(scroll);
	scroll.append(row);
	let offset = 700;
	Object.defineProperty(scroll, "scrollTop", {
		get: () => offset,
		set: (value: number) => { offset = Math.trunc(value); },
	});
	let position = 696;
	row.getBoundingClientRect = () => new DOMRect(0, position - scroll.scrollTop, 300, 26);
	const remove = rememberRowPosition(scroll);
	position -= 77.90625;
	remove();
	expect(scroll.scrollTop).toBe(622);
	const reinsert = rememberRowPosition(scroll);
	position += 77.90625;
	reinsert();
	expect(scroll.scrollTop).toBe(700);
});

it("keeps the next visible row in place when the first visible row also leaves", () => {
	const scroll = document.createElement("div");
	const list = document.createElement("div");
	document.body.append(scroll);
	scroll.append(list);
	scroll.scrollTop = 75;
	scroll.getBoundingClientRect = () => new DOMRect(0, 100, 300, 100);
	const add = (top: number, height: number) => {
		const row = document.createElement("div");
		row.getBoundingClientRect = () => new DOMRect(0, top, 300, height);
		list.append(row);
		return row;
	};
	add(66, 30);
	const first = add(96, 36);
	const next = add(132, 24);
	const restore = rememberRowPosition(scroll, list);
	first.remove();
	next.getBoundingClientRect = () => new DOMRect(0, 96, 300, 24);
	restore();
	expect(scroll.scrollTop).toBe(39);
});
