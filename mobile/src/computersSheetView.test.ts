import { momentLabelIn } from "@/lib/ui/clockMoment";
import { describe, expect, it } from "vitest";
import { type ComputersState, footComputers, hostItems, renderComputersSheet, sheetComputers } from "./computersSheetView";
import { heldAccounts } from "./hostAccounts";
import { renderHostListScreen } from "./hostSettingsView";
import { hubListLabel } from "./hubs";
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

const granted = (id: string, ...granted_by: string[]): ServerRow => ({ ...host(id, id), paired: true, granted_by });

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

	it("shows direct SSH reach on the one server row under an offline computer", () => {
		const server = { ...host("second", "build"), paired: true, computer_id: "build", granted_by: ["h1"], display_label: "build · MacBook" };
		const computers = sheetComputers(state({
			servers: [server],
			hubSessions: { h1: { reachable: false } },
			places: [place(placeId("h1", "build"), "build", false)],
			hostChecks: { second: { reachable: true } },
		}));
		expect(computers).toStrictEqual([
			{ id: "h1", label: "MacBook", connected: false },
			{ id: server.id, label: "build · MacBook", connected: true, via: "h1" },
		]);
	});

	it("shows both build names, including a shared server, but keeps a phone rename and a lone name bare", () => {
		const hubs = [hub("one", "Studio Mac"), hub("two", "MacBook Pro"), hub("three", "Travel")];
		const first = { ...host("build", "build"), paired: true, granted_by: ["one"] };
		const second = { ...first, id: "second", computer_id: "build", granted_by: ["three", "two"] };
		const names = (servers: ServerRow[]) => sheetComputers(state({ hubs, servers })).map(row => row.label);
		expect(names([first])).toEqual(["MacBook Pro", "Studio Mac", "build", "Travel"]);
		expect(names([
			{ ...first, display_label: "build · Studio Mac" },
			{ ...second, display_label: "build · MacBook Pro" },
			host("mine", "build"),
		])).toEqual(["MacBook Pro", "build · MacBook Pro", "Studio Mac", "build · Studio Mac", "Travel", "build"]);
		expect(names([first, { ...second, label: "My server" }])).toEqual(["MacBook Pro", "My server", "Studio Mac", "build", "Travel"]);
	});

	it("lists a grant with no agents under its online computer and honors failed checks", () => {
		const servers = [granted("eval", "h1")];
		const computer = { id: "h1", label: "MacBook", connected: true };
		const server = { id: "eval", label: "eval", connected: true, via: "h1" };
		expect(sheetComputers(state({ servers }))).toStrictEqual([computer, server]);
		expect(sheetComputers(state({ servers, places: [] }))).toStrictEqual([computer, server]);
		expect(sheetComputers(state({ servers, hostChecks: { eval: { reachable: false } } }))).toStrictEqual([
			computer, { ...server, connected: false },
		]);
		const reports = [{ server_id: "eval", server_label: "eval", outcome: { state: "timed_out" as const, seconds: 5 } }];
		expect(sheetComputers(state({ servers, reports }))).toStrictEqual([computer, { ...server, connected: false }]);
	});

	it("requires positive direct reach while offline and gives a check precedence over a listing", () => {
		const offline = state({
			hubSessions: {},
			servers: [granted("gpu", "h1")],
			places: [place(placeId("h1", "gpu"), "gpu", true)],
		});
		const computer = { id: "h1", label: "MacBook", connected: false };
		const server = { id: "gpu", label: "gpu", via: "h1", connected: false };
		const reports = [{ server_id: "gpu", server_label: "gpu", outcome: { state: "listed" as const, sessions: [] } }];
		expect(sheetComputers({ ...offline, places: [] })).toStrictEqual([computer, server]);
		const unread = { id: placeId("h1", "gpu"), label: "gpu", reachable: false };
		expect(sheetComputers({ ...offline, places: [unread] })).toStrictEqual([computer, server]);
		expect(sheetComputers(offline)).toStrictEqual([computer, { ...server, asOfMs: READ }]);
		expect(sheetComputers({ ...offline, reports })).toStrictEqual([computer, { ...server, connected: true }]);
		expect(sheetComputers({ ...offline, reports, hostChecks: { gpu: { reachable: false } } })).toStrictEqual([
			computer, { ...server, asOfMs: READ },
		]);
	});

	it("uses direct reach when an online computer cannot reach the server", () => {
		const input = state({ servers: [granted("gpu", "h1")], places: [place(placeId("h1", "gpu"), "gpu", false)] });
		expect(rows(sheetComputers(input))).toEqual([["MacBook", true, undefined, undefined], ["gpu", false, "h1", READ]]);
		expect(sheetComputers({ ...input, hostChecks: { gpu: { reachable: true } } })[1]).toStrictEqual({
			id: "gpu", label: "gpu", via: "h1", connected: true,
		});
	});

	it("keeps same-box servers distinct in the sheet and in Settings Hosts", () => {
		const first = { ...granted("build", "h1"), display_label: "build · MacBook" };
		const second = { ...granted("dure:mobile:1:build", "h2"), computer_id: "build", display_label: "build · Studio" };
		const input = state({
			hubs: [hub("h1", "MacBook"), hub("h2", "Studio")],
			servers: [first, second],
			places: [place(placeId("h1", "build"), "build", true), place(placeId("h2", "build"), "build", false)],
			hostChecks: { build: { reachable: true } },
		});
		expect(sheetComputers(input)).toStrictEqual([
			{ id: "h1", label: "MacBook", connected: true },
			{ id: first.id, label: first.display_label, connected: true, via: "h1" },
			{ id: "h2", label: "Studio", connected: false },
			{ id: second.id, label: second.display_label, connected: false, via: "h2", asOfMs: READ },
		]);
		expect(hostItems(input).map(({ id, label }) => [id, label])).toEqual([[first.id, first.display_label], [second.id, second.display_label]]);
	});

	it("sorts granted and place-only servers together by displayed name, then ID", () => {
		const input = state({
			servers: [{ ...granted("b", "h1"), label: "Zulu" }, granted("가", "h1"), { ...granted("a", "h1"), display_label: "Zulu" }],
			places: [place(placeId("h1", "lab"), "Lab", true), place(placeId("h1", "a"), "Alpha", true)],
		});
		expect(sheetComputers(input).map(row => row.id)).toEqual(["h1", "가", placeId("h1", "lab"), "a", "b"]);
	});

	it("leaves typed, unrecorded and forgotten grants below the computers in host order", () => {
		const input = state({
			servers: [host("lab", "Lab"), { ...host("old", "Old"), paired: true }, granted("empty"), granted("gone", "forgotten")],
			hostChecks: { old: { reachable: false } },
			reports: [{ server_id: "gone", server_label: "gone", outcome: { state: "timed_out", seconds: 5 } }],
		});
		expect(sheetComputers(input)).toStrictEqual([
			{ id: "h1", label: "MacBook", connected: true },
			{ id: "lab", label: "Lab", connected: true },
			{ id: "old", label: "Old", connected: false },
			{ id: "empty", label: "empty", connected: true },
			{ id: "gone", label: "gone", connected: false },
		]);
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

describe("a server granted by two computers", () => {
	const shared = state({
		hubs: [hub("h2", "Studio"), hub("h1", "MacBook")],
		servers: [granted("eval", "h2", "h1", "forgotten")],
		places: [
			place(placeId("h1", "eval"), "eval", false),
			{ ...place(placeId("h2", "eval"), "eval", true), readAtMs: READ + 1 },
			{ ...place(placeId("forgotten", "eval"), "eval", true), readAtMs: NOW },
		],
	});
	const laptop = { id: "h1", label: "MacBook", connected: true };
	const studio = { id: "h2", label: "Studio", connected: true };
	const server = { id: "eval", label: "eval", connected: true, via: "h1" };

	it("uses the first online computer in sheet order even when only the second reaches the server", () => {
		const hubSessions = { h1: { reachable: true }, h2: { reachable: true } };
		expect(sheetComputers({ ...shared, hubSessions, hostChecks: { eval: { reachable: false } } })).toStrictEqual([laptop, server, studio]);
	});

	it("moves to the second computer when the first goes offline, even with no listed agents on the second", () => {
		const hubSessions = { h1: { reachable: false }, h2: { reachable: true } };
		const expected = [{ ...laptop, connected: false }, studio, { ...server, via: "h2" }];
		expect(sheetComputers({ ...shared, hubSessions })).toStrictEqual(expected);
		expect(sheetComputers({ ...shared, hubSessions, places: [place(placeId("h1", "eval"), "eval", false)] })).toStrictEqual(expected);
	});

	it("uses the newest read from a paired granter when both are offline, unless the phone reaches it", () => {
		const offline = { ...shared, hubSessions: {} };
		const first = { ...laptop, connected: false };
		const last = { ...studio, connected: false };
		expect(sheetComputers(offline)).toStrictEqual([first, { ...server, connected: false, asOfMs: READ + 1 }, last]);
		const places = [place(placeId("h1", "eval"), "eval", true), { id: placeId("h2", "eval"), label: "eval", reachable: false }];
		expect(sheetComputers({ ...offline, places })).toStrictEqual([first, { ...server, connected: false, asOfMs: READ }, last]);
		expect(sheetComputers({ ...offline, hostChecks: { eval: { reachable: true } } })).toStrictEqual([first, server, last]);
	});

	it("reports disconnected when another online granter's live read failed even if the first has no listed agents", () => {
		const hubSessions = { h1: { reachable: true }, h2: { reachable: true } };
		const places = [place(placeId("h2", "eval"), "eval", false)];
		expect(sheetComputers({ ...shared, hubSessions, places })).toStrictEqual([
			laptop,
			{ ...server, connected: false, asOfMs: READ },
			studio,
		]);
		expect(sheetComputers({ ...shared, hubSessions, places, hostChecks: { eval: { reachable: true } } })).toStrictEqual([
			laptop,
			server,
			studio,
		]);
	});

	it("keeps a typed-in host standalone even when its ID matches a paired computer's box place", () => {
		const typed = host("eval", "My eval");
		expect(sheetComputers(state({
			servers: [typed],
			places: [place(placeId("h1", "eval"), "eval", true)],
		}))).toStrictEqual([
			laptop,
			{ id: placeId("h1", "eval"), label: "eval", connected: true, via: "h1" },
			{ id: "eval", label: "My eval", connected: true },
		]);
	});
});

describe("a server whose own hub is also paired", () => {
	const account = { user: "dev", host_key_fingerprints: ["SHA256:x"] };
	const own = (id = "own-1"): HubRow => ({ ...hub(id, "build"), account });
	const mac = hub("h1", "MacBook");
	const grantedBuild = granted("build", "h1");
	const sheetFor = (
		hubs: HubRow[],
		hubSessions: ComputersState["hubSessions"],
		servers: ServerRow[],
		places?: PlaceReach[],
	) => sheetComputers(state({
		hubs,
		hubSessions,
		servers,
		places,
		held: heldAccounts(hubs, servers, [], hubListLabel),
	}));

	it("gives way while its own hub answers and counts two rows with one connected when the computer is off", () => {
		const hubs = [own(), mac];
		const computers = sheetFor(
			hubs,
			{ "own-1": { reachable: true }, h1: { reachable: false } },
			[grantedBuild],
			[place(placeId("h1", "build"), "build", false)],
		);
		expect(computers).toStrictEqual([
			{ id: "own-1", label: hubListLabel(own()), connected: true },
			{ id: "h1", label: "MacBook", connected: false },
		]);
		expect(footComputers(computers)).toEqual({ paired: 2, connected: 1, away: "MacBook" });
	});

	it("keeps the server's row under the computer when its own hub does not answer", () => {
		const hubs = [own(), mac];
		const computers = sheetFor(
			hubs,
			{ "own-1": { reachable: false }, h1: { reachable: true } },
			[grantedBuild],
		);
		expect(computers).toStrictEqual([
			{ id: "own-1", label: hubListLabel(own()), connected: false },
			{ id: "h1", label: "MacBook", connected: true },
			{ id: "build", label: "build", connected: true, via: "h1" },
		]);
	});

	it("gives way when an older pairing of the same account is off and a newer pairing answers", () => {
		const hubs = [own("own-1"), own("own-2"), mac];
		const computers = sheetFor(
			hubs,
			{ "own-1": { reachable: false }, "own-2": { reachable: true }, h1: { reachable: false } },
			[grantedBuild],
		);
		expect(computers).toStrictEqual([
			{ id: "own-1", label: hubListLabel(own("own-1")), connected: false },
			{ id: "own-2", label: hubListLabel(own("own-2")), connected: true },
			{ id: "h1", label: "MacBook", connected: false },
		]);
	});

	it("keeps a row of its own for another user on the same machine, and keeps typed-in hosts standalone", () => {
		const hubs = [own(), mac];
		const ops = { ...granted("ops-build", "h1"), label: "build (ops)", username: "ops" };
		const typed = host("typed-build", "typed build");
		const computers = sheetFor(
			hubs,
			{ "own-1": { reachable: true }, h1: { reachable: true } },
			[grantedBuild, ops, typed],
		);
		expect(computers).toStrictEqual([
			{ id: "own-1", label: hubListLabel(own()), connected: true },
			{ id: "h1", label: "MacBook", connected: true },
			{ id: "ops-build", label: "build (ops)", connected: true, via: "h1" },
			{ id: "typed-build", label: "typed build", connected: true },
		]);
	});
});

describe("the foot's count of the sheet", () => {
	const computer = (label: string, connected: boolean, via?: string) => ({ id: label, label, connected, ...(via ? { via } : {}) });

	it("counts each server once and names only the offline computer when one server answers directly", () => {
		const computers = sheetComputers(state({
			hubSessions: { h1: { reachable: false } },
			servers: [granted("build", "h1"), granted("gpu", "h1")],
			places: [place(placeId("h1", "build"), "build", false), place(placeId("h1", "gpu"), "gpu", false)],
			hostChecks: { build: { reachable: true }, gpu: { reachable: false } },
		}));
		expect(footComputers(computers)).toEqual({ paired: 3, connected: 1, away: "MacBook" });
	});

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
