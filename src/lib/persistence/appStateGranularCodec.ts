// Pure bijective decomposition of the `agent-ide` workspace blob into granular
// SQLite rows so editing a single agent, Space layout, project, account, SSH
// host, or custom theme writes only the changed row(s) instead of rewriting
// the entire multi-megabyte workspace document (#5271).
import type { NativeClientStorageEntry } from "@/lib/ipc/clientStorage";

const APP_STATE_GRANULAR_PREFIX = "agent-ide:v2:";
export const APP_STATE_META_KEY = `${APP_STATE_GRANULAR_PREFIX}meta`;
const LAYOUT_KEY_PREFIX = `${APP_STATE_GRANULAR_PREFIX}layout:`;
const MAX_ROW_KEY_UTF8_BYTES = 1024;

const utf8Encoder = new TextEncoder();

const ENTITY_ARRAY_COLLECTIONS = [
	{
		field: "agents",
		prefix: `${APP_STATE_GRANULAR_PREFIX}agent:`,
		orderKey: "agentsOrder",
	},
	{
		field: "projects",
		prefix: `${APP_STATE_GRANULAR_PREFIX}project:`,
		orderKey: "projectsOrder",
	},
	{
		field: "accounts",
		prefix: `${APP_STATE_GRANULAR_PREFIX}account:`,
		orderKey: "accountsOrder",
	},
	{
		field: "sshHosts",
		prefix: `${APP_STATE_GRANULAR_PREFIX}ssh:`,
		orderKey: "sshHostsOrder",
	},
	{
		field: "customThemes",
		prefix: `${APP_STATE_GRANULAR_PREFIX}theme:`,
		orderKey: "customThemesOrder",
	},
] as const;

type MetaDocument = {
	version?: unknown;
	topKeys?: string[];
	stateKeys?: string[];
	state: Record<string, unknown>;
	orders: Record<string, string[]>;
	layoutsGranular?: boolean;
};

function isPlainRecord(value: unknown): value is Record<string, unknown> {
	return value !== null && typeof value === "object" && !Array.isArray(value);
}

export function isGranularAppStateKey(key: string): boolean {
	return key.startsWith(APP_STATE_GRANULAR_PREFIX);
}

function encodeRowKey(prefix: string, id: string): string | null {
	let encoded: string;
	try {
		encoded = encodeURIComponent(id);
	} catch {
		// Unpaired UTF-16 surrogates throw URIError; fall back to meta storage.
		return null;
	}
	const key = `${prefix}${encoded}`;
	if (utf8Encoder.encode(key).length > MAX_ROW_KEY_UTF8_BYTES) return null;
	return key;
}

/** Extracts an id-keyed array into per-entity rows if every element is a record
 * with a unique non-empty string `id`, encodable row key <= 1024 bytes, and
 * JSON-serializable body; otherwise returns null so the caller preserves the
 * array verbatim inside meta. */
function extractEntityArray(
	items: unknown,
	prefix: string,
	out: Map<string, string>,
): string[] | null {
	if (!Array.isArray(items)) return null;
	const ids: string[] = [];
	const seen = new Set<string>();
	const staged: Array<[string, string]> = [];
	for (const item of items) {
		if (
			!isPlainRecord(item) ||
			typeof item.id !== "string" ||
			item.id.length === 0
		) {
			return null;
		}
		if (seen.has(item.id)) return null;
		const rowKey = encodeRowKey(prefix, item.id);
		if (rowKey === null) return null;
		const serialized = JSON.stringify(item);
		if (typeof serialized !== "string") return null;
		seen.add(item.id);
		ids.push(item.id);
		staged.push([rowKey, serialized]);
	}
	for (const [key, value] of staged) out.set(key, value);
	return ids;
}

/** Extracts `state.layouts` into per-space rows if every key is encodable
 * within MAX_ROW_KEY_UTF8_BYTES and serializable; otherwise returns null so
 * layouts stay verbatim inside meta. */
function extractLayouts(
	layouts: Record<string, unknown>,
	out: Map<string, string>,
): string[] | null {
	const layoutOrder: string[] = [];
	const staged: Array<[string, string]> = [];
	for (const [spaceId, layout] of Object.entries(layouts)) {
		if (layout === undefined) continue;
		const rowKey = encodeRowKey(LAYOUT_KEY_PREFIX, spaceId);
		if (rowKey === null) return null;
		const serialized = JSON.stringify(layout);
		if (typeof serialized !== "string") return null;
		layoutOrder.push(spaceId);
		staged.push([rowKey, serialized]);
	}
	for (const [key, value] of staged) out.set(key, value);
	return layoutOrder;
}

/** Decomposes a parsed `{ version, state }` app store document into granular
 * row entries. Returns `null` if the document does not have the expected object
 * structure (caller falls back to storing the raw string verbatim). */
export function decomposeAppStateObject(
	doc: unknown,
): Map<string, string> | null {
	if (!isPlainRecord(doc) || !isPlainRecord(doc.state)) return null;
	// Only decompose standard Zustand `{ state, version? }` envelopes so
	// unknown top-level fields never get dropped on reassembly.
	for (const key of Object.keys(doc)) {
		if (key !== "state" && key !== "version" && doc[key] !== undefined) {
			return null;
		}
	}

	const rows = new Map<string, string>();
	const topKeys = Object.keys(doc).filter((key) => doc[key] !== undefined);
	const stateKeys: string[] = [];
	const metaStateEntries: Array<[string, unknown]> = [];
	const orders: Record<string, string[]> = {};
	let layoutsGranular = false;

	for (const [field, value] of Object.entries(doc.state)) {
		if (value === undefined) continue;
		stateKeys.push(field);
		const arraySpec = ENTITY_ARRAY_COLLECTIONS.find((c) => c.field === field);
		if (arraySpec) {
			const order = extractEntityArray(value, arraySpec.prefix, rows);
			if (order !== null) {
				orders[arraySpec.orderKey] = order;
				continue;
			}
		} else if (field === "layouts" && isPlainRecord(value)) {
			const layoutOrder = extractLayouts(value, rows);
			if (layoutOrder !== null) {
				layoutsGranular = true;
				orders.layoutsOrder = layoutOrder;
				continue;
			}
		}
		metaStateEntries.push([field, value]);
	}

	const meta: MetaDocument = {
		...(doc.version !== undefined ? { version: doc.version } : {}),
		topKeys,
		stateKeys,
		state: Object.fromEntries(metaStateEntries),
		orders,
		...(layoutsGranular ? { layoutsGranular: true } : {}),
	};
	const serializedMeta = JSON.stringify(meta);
	if (typeof serializedMeta !== "string") return null;
	rows.set(APP_STATE_META_KEY, serializedMeta);
	return rows;
}

/** Parses and decomposes a raw JSON `agent-ide` string into granular rows, or
 * returns `null` if invalid/non-object JSON (preserving corrupt-recovery paths). */
export function decomposeAppStateJson(raw: string): Map<string, string> | null {
	try {
		return decomposeAppStateObject(JSON.parse(raw));
	} catch {
		return null;
	}
}

/** Reassembles the canonical `agent-ide` JSON string from granular rows in
 * `rows`, or returns `null` if no granular app state is stored. Preserves key
 * order recorded in `meta` so round-tripping a serialized Zustand envelope is
 * byte-for-byte identical. */
export function reassembleAppStateJson(
	rows: ReadonlyMap<string, string>,
): string | null {
	const metaRaw = rows.get(APP_STATE_META_KEY);
	if (metaRaw === undefined) return null;
	let meta: MetaDocument;
	try {
		const parsed = JSON.parse(metaRaw);
		if (!isPlainRecord(parsed) || !isPlainRecord(parsed.state)) return null;
		meta = parsed as MetaDocument;
	} catch {
		return null;
	}

	const stateFields = new Map<string, unknown>(Object.entries(meta.state));
	const orders = isPlainRecord(meta.orders) ? meta.orders : {};

	for (const spec of ENTITY_ARRAY_COLLECTIONS) {
		const order = orders[spec.orderKey];
		if (!Array.isArray(order)) continue;
		const items: unknown[] = [];
		for (const id of order) {
			if (typeof id !== "string") continue;
			const rowKey = encodeRowKey(spec.prefix, id);
			if (rowKey === null) continue;
			const rawItem = rows.get(rowKey);
			if (rawItem === undefined) continue;
			try {
				items.push(JSON.parse(rawItem));
			} catch {
				// Skip corrupt individual entity row rather than failing whole hydration.
			}
		}
		stateFields.set(spec.field, items);
	}

	if (meta.layoutsGranular) {
		const layoutEntries: Array<[string, unknown]> = [];
		const seenLayouts = new Set<string>();
		if (Array.isArray(orders.layoutsOrder)) {
			// Trust `orders.layoutsOrder` as authoritative so orphaned layout rows
			// from an earlier failed delete cannot resurrect as zombie layouts.
			for (const spaceId of orders.layoutsOrder) {
				if (typeof spaceId !== "string" || seenLayouts.has(spaceId)) continue;
				const rowKey = encodeRowKey(LAYOUT_KEY_PREFIX, spaceId);
				if (rowKey === null) continue;
				const rawLayout = rows.get(rowKey);
				if (rawLayout === undefined) continue;
				seenLayouts.add(spaceId);
				try {
					layoutEntries.push([spaceId, JSON.parse(rawLayout)]);
				} catch {
					// Skip corrupt individual layout row rather than failing whole hydration.
				}
			}
		} else {
			for (const [key, rawLayout] of rows) {
				if (!key.startsWith(LAYOUT_KEY_PREFIX)) continue;
				const encodedId = key.slice(LAYOUT_KEY_PREFIX.length);
				let spaceId: string;
				try {
					spaceId = decodeURIComponent(encodedId);
				} catch {
					continue;
				}
				if (seenLayouts.has(spaceId)) continue;
				seenLayouts.add(spaceId);
				try {
					layoutEntries.push([spaceId, JSON.parse(rawLayout)]);
				} catch {
					// Skip corrupt individual layout row rather than failing whole hydration.
				}
			}
		}
		stateFields.set("layouts", Object.fromEntries(layoutEntries));
	}

	const orderedStateEntries: Array<[string, unknown]> = [];
	const emittedStateKeys = new Set<string>();
	if (Array.isArray(meta.stateKeys)) {
		for (const key of meta.stateKeys) {
			if (typeof key !== "string" || !stateFields.has(key)) continue;
			emittedStateKeys.add(key);
			orderedStateEntries.push([key, stateFields.get(key)]);
		}
	}
	for (const [key, value] of stateFields) {
		if (!emittedStateKeys.has(key)) {
			orderedStateEntries.push([key, value]);
		}
	}
	const state = Object.fromEntries(orderedStateEntries);

	const topEntries: Array<[string, unknown]> = [];
	const topKeys = Array.isArray(meta.topKeys)
		? meta.topKeys
		: ["state", "version"];
	const emittedTop = new Set<string>();
	for (const key of topKeys) {
		if (key === "state" && !emittedTop.has("state")) {
			emittedTop.add("state");
			topEntries.push(["state", state]);
		} else if (
			key === "version" &&
			meta.version !== undefined &&
			!emittedTop.has("version")
		) {
			emittedTop.add("version");
			topEntries.push(["version", meta.version]);
		}
	}
	if (!emittedTop.has("state")) topEntries.push(["state", state]);
	if (meta.version !== undefined && !emittedTop.has("version")) {
		topEntries.push(["version", meta.version]);
	}

	return JSON.stringify(Object.fromEntries(topEntries));
}

/** Computes minimal `{ set, delete }` row operations to transform `previous`
 * granular rows into `next` granular rows. */
export function diffGranularRows(
	previous: ReadonlyMap<string, string>,
	next: ReadonlyMap<string, string>,
): { set: NativeClientStorageEntry[]; delete: string[] } {
	const set: NativeClientStorageEntry[] = [];
	const del: string[] = [];
	for (const [key, value] of next) {
		if (previous.get(key) !== value) {
			set.push({ key, value });
		}
	}
	for (const key of previous.keys()) {
		if (!next.has(key)) {
			del.push(key);
		}
	}
	return { set, delete: del };
}
