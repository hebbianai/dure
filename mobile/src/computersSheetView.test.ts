import { momentLabelIn } from "@/lib/ui/clockMoment";
import { describe, expect, it } from "vitest";
import { type ComputersState, footComputers, hostItems, renderComputersSheet, sheetComputers } from "./computersSheetView";
import { renderHostListScreen } from "./hostSettingsView";
import { currentLanguage, t } from "./i18n";
import type { HubRow, ServerRow } from "./ipc";
import type { PlaceReach } from "./personalInbox";
import { placeId } from "./personalPlaces";

const NOW = Date.UTC(2026, 11, 22, 9, 0);
const READ = NOW - 20 * 60_000;

const hub = (id: string, label: string): HubRow => ({ id, box_label: label, endpoint: "192.168.0.12:47821", relay_offered: true });

const host = (id: string, label: string): ServerRow => ({
	id,
	label,
	host: `${id}.example`,
	port: 22,
	username: "dev",
	host_key_fingerprint: "SHA256:x",
	paired: false,
	attach_key_confinement: "",
	has_attach_key: true,
	has_list_key: true,
});

const place = (id: string, label: string, reachable: boolean): PlaceReach => ({ id, label, reachable, readAtMs: READ });

const state = (overrides: Partial<ComputersState>): ComputersState => ({
	hubs: [hub("h1", "MacBook")],
	hubSessions: { h1: { reachable: true } },
	servers: [],
	hostChecks: {},
	...overrides,
});

const rows = (computers: ReturnType<typeof sheetComputers>) =>
	computers.map(({ label, connected, via, asOfMs }) => [label, connected, via, asOfMs]);

describe("the computers sheet", () => {
	it("shows both names in Settings Hosts and opens the second server with its phone ID", () => {
		const first = { ...host("build", "build"), paired: true, granted_by: ["h1"], display_label: "build · MacBook" };
		const row = { ...first, id: "second", computer_id: "build", granted_by: ["h2"], display_label: "build · Studio Mac" };
		let opened: string | undefined;
		const screen = renderHostListScreen(
			{ hosts: hostItems(state({ servers: [first, row] })) },
			{ back() {}, add() {}, open(id) { opened = id; } },
		);
		const buttons = screen.querySelectorAll<HTMLButtonElement>(".host-settings__list-row");
		expect(buttons).toHaveLength(2);
		expect(buttons[0].textContent).toContain(first.display_label);
		const button = buttons[1];
		expect(button.textContent).toContain("build · Studio Mac");
		button.click();
		expect(opened).toBe(row.id);
	});

	it("keeps the connected SSH row when the computer listing the same server is offline", () => {
		const server = { ...host("second", "build"), paired: true, computer_id: "build", granted_by: ["h1"], display_label: "build · MacBook" };
		const computers = sheetComputers(state({
			servers: [server],
			hubSessions: { h1: { reachable: false } },
			places: [place(placeId("h1", "build"), "build", false)],
			hostChecks: { second: { reachable: true } },
		}));
		expect(rows(computers)).toEqual([
			["MacBook", false, undefined, undefined],
			["build · MacBook", false, "h1", READ],
			["build · MacBook", true, undefined, undefined],
		]);
		expect(computers[2].id).toBe(server.id);
	});

	it("shows both build names, including a shared server, but keeps a phone rename and a lone name bare", () => {
		const hubs = [hub("one", "Studio Mac"), hub("two", "MacBook Pro"), hub("three", "Travel")];
		const first = { ...host("build", "build"), paired: true, granted_by: ["one"] };
		const second = { ...first, id: "second", computer_id: "build", granted_by: ["three", "two"] };
		const names = (servers: ServerRow[]) => sheetComputers(state({ hubs, servers })).slice(hubs.length).map(row => row.label);
		expect(names([first])).toEqual(["build"]);
		expect(names([
			{ ...first, display_label: "build · Studio Mac" },
			{ ...second, display_label: "build · MacBook Pro" },
			host("mine", "build"),
		])).toEqual(["build · Studio Mac", "build · MacBook Pro", "build"]);
		expect(names([first, { ...second, label: "My server" }])).toEqual(["build", "My server"]);
	});

	it("lists the servers whose agents a computer brings under it, each answering while its computer does", () => {
		const places = [
			place(placeId("h1", "gpu"), "gpu-01", false),
			place("h1", "MacBook", true),
			place(placeId("h1", "build"), "build-01", true),
			place(placeId("h2", "eval"), "eval-01", true),
		];
		const hubs = [hub("h1", "MacBook"), hub("h2", "Studio")];
		expect(
			rows(sheetComputers(state({ hubs, hubSessions: { h1: { reachable: true }, h2: { reachable: false } }, servers: [host("lab", "Lab")], places }))),
		).toEqual([
			["MacBook", true, undefined, undefined],
			["build-01", true, "h1", undefined],
			["gpu-01", false, "h1", READ],
			["Studio", false, undefined, undefined],
			["eval-01", false, "h2", READ],
			["Lab", true, undefined, undefined],
		]);
	});

	it("gives how old a computer's messages are once it can't be reached", () => {
		const computers = sheetComputers(state({ hubSessions: { h1: { reachable: false } }, places: [place("h1", "MacBook", false)] }));
		expect(rows(computers)).toEqual([["MacBook", false, undefined, READ]]);
		const sheet = renderComputersSheet(computers, { dismiss: () => {}, pair: () => {}, addHost: () => {} }, NOW);
		expect(sheet.querySelector(".computers-sheet__state")?.textContent).toBe(
			t("computers.asOf", { time: momentLabelIn(currentLanguage(), READ, NOW) }),
		);
	});

	it("says a server stands under its computer, and of one never read only that it isn't connected", () => {
		const places = [place(placeId("h1", "gpu"), "gpu-01", false), { id: placeId("h1", "new"), label: "new-01", reachable: false }];
		const sheet = renderComputersSheet(sheetComputers(state({ places })), { dismiss: () => {}, pair: () => {}, addHost: () => {} }, NOW);
		const items = [...sheet.querySelectorAll(".computers-sheet__computer")];
		expect(items.map((item) => item.querySelector(".computers-sheet__label")?.textContent)).toEqual(["MacBook", "gpu-01", "new-01"]);
		expect(items.map((item) => item.classList.contains("computers-sheet__computer--server"))).toEqual([false, true, true]);
		expect(items.map((item) => item.querySelector(".computers-sheet__state")?.textContent)).toEqual([
			t("연결됨"),
			t("computers.asOf", { time: momentLabelIn(currentLanguage(), READ, NOW) }),
			t("연결 안 됨"),
		]);
	});
});

describe("the foot's count of the sheet", () => {
	const computer = (label: string, connected: boolean, via?: string) => ({ id: label, label, connected, ...(via ? { via } : {}) });

	it("names the only one that can't be reached while another answers", () => {
		expect(footComputers([computer("MacBook", true), computer("gpu-01", false, "MacBook")])).toEqual({
			paired: 2,
			connected: 1,
			away: "gpu-01",
		});
	});

	it("names a computer that can't be reached, not its servers, which it takes with it", () => {
		const laptopDown = [
			computer("MacBook", false),
			computer("build-01", false, "MacBook"),
			computer("gpu-01", false, "MacBook"),
			computer("Studio", true),
		];
		expect(footComputers(laptopDown)).toEqual({ paired: 4, connected: 1, away: "MacBook" });
	});

	it("doesn't name what a row that answers is also called, as a computer paired twice", () => {
		expect(footComputers([computer("Studio", true), { id: "old", label: "Studio", connected: false }])).toEqual({
			paired: 2,
			connected: 1,
		});
	});

	it("counts when a server of a computer that answers is out besides a computer that is", () => {
		const two = [computer("MacBook", false), computer("Studio", true), computer("gpu-01", false, "Studio")];
		expect(footComputers(two)).toEqual({ paired: 3, connected: 1 });
	});

	it("counts when several can't be reached, none answers, or all do", () => {
		expect(footComputers([computer("MacBook", true), computer("gpu-01", false), computer("Lab", false)])).toEqual({
			paired: 3,
			connected: 1,
		});
		expect(footComputers([computer("MacBook", false)])).toEqual({ paired: 1, connected: 0 });
		expect(footComputers([computer("MacBook", true), computer("gpu-01", true)])).toEqual({ paired: 2, connected: 2 });
		expect(footComputers([])).toEqual({ paired: 0, connected: 0 });
	});
});
