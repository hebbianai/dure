import { describe, expect, it } from "vitest";
import {
	APP_STATE_META_KEY,
	decomposeAppStateJson,
	decomposeAppStateObject,
	diffGranularRows,
	isGranularAppStateKey,
	reassembleAppStateJson,
} from "@/lib/persistence/appStateGranularCodec";

function makeWorkspaceDoc(agentCount: number, spaceCount: number) {
	const agents = Array.from({ length: agentCount }, (_, i) => ({
		id: `agent-${i}`,
		name: `Agent ${i}`,
		provider: "claude",
		workingDir: `/work/repo-${i % 5}`,
		draftText: `draft body ${i} `.repeat(20),
	}));
	const layouts: Record<string, unknown> = {};
	for (let s = 0; s < spaceCount; s += 1) {
		layouts[`space:${s}/main %1`] = {
			grid: { width: 1200, height: 800, orientation: "HORIZONTAL" },
			panels: { [`panel-${s}`]: { id: `panel-${s}`, title: `Space ${s}` } },
		};
	}
	return {
		state: {
			uiPrefs: { theme: "dark", fontSize: 13 },
			activeDesktopId: "space:0/main %1",
			agents,
			projects: [{ id: "proj-1", name: "Dure", path: "/work/dure" }],
			accounts: [{ id: "acct-1", label: "Work" }],
			sshHosts: [{ id: "ssh-1", host: "dev.example" }],
			customThemes: [{ id: "theme-1", name: "Slate" }],
			layouts,
			unknownFutureFlag: { nested: true },
		},
		version: 16,
	};
}

describe("appStateGranularCodec", () => {
	it("round-trips a full workspace document byte-for-byte", () => {
		const doc = makeWorkspaceDoc(10, 4);
		const raw = JSON.stringify(doc);

		const rows = decomposeAppStateJson(raw);
		expect(rows).not.toBeNull();
		expect(rows?.has(APP_STATE_META_KEY)).toBe(true);
		expect(rows?.has("agent-ide:v2:agent:agent-0")).toBe(true);
		expect(
			rows?.has(
				`agent-ide:v2:layout:${encodeURIComponent("space:0/main %1")}`,
			),
		).toBe(true);

		for (const key of rows!.keys()) {
			expect(isGranularAppStateKey(key)).toBe(true);
		}

		expect(reassembleAppStateJson(rows!)).toBe(raw);
	});

	it("emits only the single changed row when updating 1 of 100 agents", () => {
		const baseDoc = makeWorkspaceDoc(100, 10);
		const baseRows = decomposeAppStateObject(baseDoc)!;
		const fullBlobBytes = JSON.stringify(baseDoc).length;
		expect(fullBlobBytes).toBeGreaterThan(30_000);

		const updatedDoc = {
			...baseDoc,
			state: {
				...baseDoc.state,
				agents: baseDoc.state.agents.map((agent, i) =>
					i === 42 ? { ...agent, draftText: "updated draft text" } : agent,
				),
			},
		};
		const nextRows = decomposeAppStateObject(updatedDoc)!;
		const diff = diffGranularRows(baseRows, nextRows);

		expect(diff.delete).toEqual([]);
		expect(diff.set).toHaveLength(1);
		expect(diff.set[0].key).toBe("agent-ide:v2:agent:agent-42");
		expect(diff.set[0].value.length).toBeLessThan(1024);
		expect(reassembleAppStateJson(nextRows)).toBe(JSON.stringify(updatedDoc));
	});

	it("emits only the single changed layout row when updating 1 of 10 Spaces", () => {
		const baseDoc = makeWorkspaceDoc(100, 10);
		const baseRows = decomposeAppStateObject(baseDoc)!;

		const targetSpace = "space:7/main %1";
		const updatedDoc = {
			...baseDoc,
			state: {
				...baseDoc.state,
				layouts: {
					...baseDoc.state.layouts,
					[targetSpace]: {
						grid: { width: 1440, height: 900, orientation: "VERTICAL" },
						panels: { "panel-7": { id: "panel-7", title: "Moved" } },
					},
				},
			},
		};
		const nextRows = decomposeAppStateObject(updatedDoc)!;
		const diff = diffGranularRows(baseRows, nextRows);

		expect(diff.delete).toEqual([]);
		expect(diff.set).toHaveLength(1);
		expect(diff.set[0].key).toBe(
			`agent-ide:v2:layout:${encodeURIComponent(targetSpace)}`,
		);
		expect(reassembleAppStateJson(nextRows)).toBe(JSON.stringify(updatedDoc));
	});

	it("deletes removed entity rows and preserves empty arrays/layouts", () => {
		const baseDoc = makeWorkspaceDoc(3, 2);
		const baseRows = decomposeAppStateObject(baseDoc)!;

		const trimmedDoc = {
			...baseDoc,
			state: {
				...baseDoc.state,
				agents: [],
				layouts: {},
			},
		};
		const nextRows = decomposeAppStateObject(trimmedDoc)!;
		const diff = diffGranularRows(baseRows, nextRows);

		expect(diff.delete).toHaveLength(5);
		expect(diff.set.map((entry) => entry.key)).toEqual([APP_STATE_META_KEY]);
		expect(reassembleAppStateJson(nextRows)).toBe(JSON.stringify(trimmedDoc));
	});

	it("preserves in-place mutations accurately without stale serialization", () => {
		const doc = makeWorkspaceDoc(2, 1);
		const first = decomposeAppStateObject(doc)!;
		doc.state.agents[0].name = "Mutated In Place";
		const second = decomposeAppStateObject(doc)!;
		const diff = diffGranularRows(first, second);

		expect(diff.set.map((entry) => entry.key)).toEqual([
			"agent-ide:v2:agent:agent-0",
		]);
		expect(JSON.parse(diff.set[0].value).name).toBe("Mutated In Place");
	});

	it("handles special keys safely and falls back cleanly on invalid or non-standard inputs", () => {
		expect(decomposeAppStateJson("{not json")).toBeNull();
		expect(decomposeAppStateObject(null)).toBeNull();
		expect(decomposeAppStateObject({ state: {}, extraTop: 1 })).toBeNull();

		// Duplicate ids keep the array intact in meta instead of losing items.
		const dupDoc = {
			state: {
				agents: [
					{ id: "dup", name: "first" },
					{ id: "dup", name: "second" },
				],
			},
			version: 1,
		};
		const dupRows = decomposeAppStateObject(dupDoc)!;
		expect(dupRows.size).toBe(1);
		expect(reassembleAppStateJson(dupRows)).toBe(JSON.stringify(dupDoc));

		// `__proto__` layout key stays an own property and does not pollute prototypes.
		const protoRaw = JSON.stringify({
			state: {
				layouts: Object.fromEntries([["__proto__", { panel: 1 }]]),
			},
			version: 1,
		});
		const protoRows = decomposeAppStateJson(protoRaw)!;
		const reassembled = reassembleAppStateJson(protoRows)!;
		expect(reassembled).toBe(protoRaw);
		expect(({} as Record<string, unknown>).panel).toBeUndefined();
	});

	it("handles lone surrogates, oversized keys, undefined fields, partial row corruption, and prevents zombie layouts", () => {
		// Lone UTF-16 surrogate id falls back to meta without throwing URIError.
		const loneSurrogateDoc = {
			state: {
				agents: [{ id: "bad-\ud800-id", name: "Lone" }],
				optionalField: undefined,
			},
			version: 2,
		};
		const surrogateRows = decomposeAppStateObject(loneSurrogateDoc)!;
		expect(surrogateRows.size).toBe(1);
		expect(reassembleAppStateJson(surrogateRows)).toBe(
			JSON.stringify(loneSurrogateDoc),
		);

		// Oversized row key (> 1024 UTF-8 bytes after encoding) falls back to meta.
		const hugeIdDoc = {
			state: {
				layouts: { [`space-${"a".repeat(1100)}`]: { grid: {} } },
			},
			version: 2,
		};
		const hugeRows = decomposeAppStateObject(hugeIdDoc)!;
		expect(hugeRows.size).toBe(1);
		expect(reassembleAppStateJson(hugeRows)).toBe(JSON.stringify(hugeIdDoc));

		// Partial row corruption skips only the corrupt row rather than failing hydration.
		const doc = makeWorkspaceDoc(2, 2);
		const rows = decomposeAppStateObject(doc)!;
		rows.set("agent-ide:v2:agent:agent-1", "{corrupt");
		const recovered = JSON.parse(reassembleAppStateJson(rows)!);
		expect(recovered.state.agents).toHaveLength(1);
		expect(recovered.state.agents[0].id).toBe("agent-0");

		// Orphaned layout row absent from `orders.layoutsOrder` must NOT resurrect.
		rows.set("agent-ide:v2:layout:zombie-space", JSON.stringify({ grid: {} }));
		const withoutZombie = JSON.parse(reassembleAppStateJson(rows)!);
		expect(withoutZombie.state.layouts["zombie-space"]).toBeUndefined();
	});
});
