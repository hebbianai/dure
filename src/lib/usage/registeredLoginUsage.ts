// What a backend observed of each login registered on its own host, as
// `provider_recovery.get` serves it when asked to observe every login
// (`RegisteredLoginObservationV1`). A remote backend's logins are used on
// that host, so their menu rows read this. This computer's usage report
// serves its own accounts' limits in the same shape, read by the same reader
// (`dure_provider_profile::login_usage`), and `parseLoginUsage` reads both.
// Only the numbers a row draws are kept; anything malformed reads as unknown
// rather than costing the rest.

import { isDureDomainIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import { asRecord } from "@/lib/payloadGuards";
import {
	type SignedOutDetail,
	mergeSignedOutDetails,
	parseLoginExpiresAtMs,
	parseSignedOutDetail,
	signedOutFromCheckError,
} from "@/lib/usage/signedOutDetail";

/** One limit window that had not reset when the host looked. */
export interface LoginUsageWindow {
	usedPercent: number;
	/** A model reading can predate the general windows. */
	capturedAtMs?: number;
	/** Epoch milliseconds; null when the provider did not say. */
	resetsAtMs: number | null;
}

/** A window of the last reading that has reset since, with no reading after
 * it: when it reset, never a share used. `name` is the model a model's own
 * weekly window limits; null otherwise. */
interface LoginResetWindow {
	kind: "fiveHour" | "weekly" | "modelWeekly" | "other";
	name: string | null;
	resetAtMs: number;
}

/** One of a login's limits beside its general one, as Codex reports a
 * limit of its own for some models, by its name when the provider gives one
 * fit to show. */
interface LoginSeparateLimit {
	name: string | null;
	fiveHour: LoginUsageWindow | null;
	weekly: LoginUsageWindow | null;
}

/** Purchased credits, which keep an account working past a full window. */
export interface LoginCredits {
	unlimited: boolean;
	balance: number | null;
}

/** The app's latest account usage check of the login, which may have
 * failed since the reading. */
interface LoginUsageCheck {
	checkedAtMs: number;
	error: string | null;
}

/** What the host last recorded about one login's use. */
export interface RegisteredLoginUsage {
	/** When the reading behind the 5-hour and weekly windows was captured. */
	capturedAtMs: number | null;
	/** Which reading that is: the app's account usage check, or an active
	 * Claude session's statusLine read after it; null when there is none. */
	source: "check" | "statusLine" | null;
	fiveHour: LoginUsageWindow | null;
	weekly: LoginUsageWindow | null;
	/** Each model's own weekly window, by the provider's name for the model. */
	modelWeekly: (LoginUsageWindow & { model: string })[];
	/** Windows beside those above. Their names are identifiers, not shown,
	 * so only one Dure has a word for keeps it. */
	otherWindows: (LoginUsageWindow & { name?: "monthly" })[];
	/** Windows over one group of models (Antigravity's quotas). */
	groupWindows: (LoginUsageWindow & { group: string; window: string })[];
	/** Every group of models the reading names, its windows that reset
	 * since included: which group limits a model is read over all of them. */
	quotaGroups: string[];
	separateLimits: LoginSeparateLimit[];
	resetWindows: LoginResetWindow[];
	credits: LoginCredits | null;
	/** How many usage resets the provider offers the account. */
	usageResetsAvailable: number | null;
	lastCheck: LoginUsageCheck | null;
	/** Signed-out timestamp and observation recorded by the usage check. */
	signedOut?: SignedOutDetail | null;
}

/** One registered login as its backend observed it on its host. */
export interface RegisteredLoginReading {
	/** Whether a launch there finds it signed in; null when unknown. An
	 * agent that found it signed out since its last reading outranks a
	 * stored login that still looks valid. */
	signedIn: boolean | null;
	/** Absent when the host could not tell or does not report setup. */
	firstSetupOpen?: boolean;
	/** When and how this login was observed signed out, when signed out. */
	signedOut?: SignedOutDetail | null;
	/** Epoch milliseconds when the provider says this sign-in ends, when known
	 * and still signed in (e.g. Claude's `loginExpiresAt`). */
	loginExpiresAtMs?: number | null;
	/** Null when nothing describes the login's use. */
	usage: RegisteredLoginUsage | null;
	/** Exact provider account + organization identity pair (`group_identity`),
	 * when observed by the backend (#4643). */
	providerIdentity?: string;
}

const RESET_KINDS = new Set<LoginResetWindow["kind"]>([
	"fiveHour",
	"weekly",
	"modelWeekly",
	"other",
]);

function epochMs(value: unknown): number | null {
	return Number.isSafeInteger(value) ? (value as number) : null;
}

function usageWindow(value: unknown): LoginUsageWindow | null {
	const window = asRecord(value);
	const capturedAtMs = epochMs(window?.capturedAtMs);
	return window && Number.isFinite(window.usedPercent)
		? {
				usedPercent: window.usedPercent as number,
				...(capturedAtMs !== null && { capturedAtMs }),
				resetsAtMs: epochMs(window.resetsAtMs),
			}
		: null;
}

/** The windows in `value` that carry a name under every one of `keys`. */
function namedWindows<K extends string>(
	value: unknown,
	...keys: K[]
): (LoginUsageWindow & Record<K, string>)[] {
	return (Array.isArray(value) ? value : []).flatMap((entry) => {
		const window = usageWindow(entry);
		const record = asRecord(entry);
		if (!window || !record) return [];
		const names = keys.map((key) => [key, record[key]] as const);
		return names.every(([, name]) => typeof name === "string" && name !== "")
			? [{ ...window, ...(Object.fromEntries(names) as Record<K, string>) }]
			: [];
	});
}

function separateLimits(value: unknown): LoginSeparateLimit[] {
	return (Array.isArray(value) ? value : []).flatMap((entry) => {
		const limit = asRecord(entry);
		const fiveHour = usageWindow(limit?.fiveHour);
		const weekly = usageWindow(limit?.weekly);
		if (!limit || !(fiveHour || weekly)) return [];
		const name = typeof limit.name === "string" && limit.name ? limit.name : null;
		return [{ name, fiveHour, weekly }];
	});
}

function credits(value: unknown): LoginCredits | null {
	const credits = asRecord(value);
	if (!credits) return null;
	const balance = credits.balance;
	return {
		unlimited: credits.unlimited === true,
		balance:
			typeof balance === "number" && Number.isFinite(balance) && balance >= 0
				? balance
				: null,
	};
}

function lastCheck(value: unknown): LoginUsageCheck | null {
	const check = asRecord(value);
	const checkedAtMs = epochMs(check?.checkedAtMs);
	if (!check || checkedAtMs === null) return null;
	return {
		checkedAtMs,
		error: typeof check.error === "string" && check.error ? check.error : null,
	};
}

function resetWindows(value: unknown): LoginResetWindow[] {
	return (Array.isArray(value) ? value : []).flatMap((entry) => {
		const reset = asRecord(entry);
		const kind = reset?.kind as LoginResetWindow["kind"];
		const resetAtMs = epochMs(reset?.resetAtMs);
		if (!RESET_KINDS.has(kind) || resetAtMs === null) return [];
		return [
			{
				kind,
				name:
					kind === "modelWeekly" && typeof reset?.name === "string"
						? reset.name
						: null,
				resetAtMs,
			},
		];
	});
}

/** One login's use as a reader of the host's usage caches served it
 * (`LoginUsageV1`); null when nothing describes it or it is malformed. */
export function parseLoginUsage(value: unknown): RegisteredLoginUsage | null {
	const usage = asRecord(value);
	if (!usage) return null;
	const resets = usage.usageResetsAvailable;
	const parsedCheck = lastCheck(usage.lastCheck);
	const capturedAtMs = epochMs(usage.capturedAtMs);
	const parsedSignedOut = parseSignedOutDetail(usage.signedOut);
	const fallbackSignedOut =
		parsedCheck &&
		(capturedAtMs === null || parsedCheck.checkedAtMs >= capturedAtMs)
			? signedOutFromCheckError(parsedCheck.error, parsedCheck.checkedAtMs)
			: null;
	const signedOut = mergeSignedOutDetails(parsedSignedOut, fallbackSignedOut);
	return {
		capturedAtMs,
		source:
			usage.source === "check" || usage.source === "statusLine"
				? usage.source
				: null,
		fiveHour: usageWindow(usage.fiveHour),
		weekly: usageWindow(usage.weekly),
		modelWeekly: namedWindows(usage.modelWeekly, "model"),
		otherWindows: namedWindows(usage.otherWindows, "name").map(
			({ name, usedPercent, resetsAtMs }) => ({
				...(name === "monthly" && { name }),
				usedPercent,
				resetsAtMs,
			}),
		),
		groupWindows: namedWindows(usage.groupWindows, "group", "window"),
		quotaGroups: (Array.isArray(usage.quotaGroups) ? usage.quotaGroups : []).filter(
			(group): group is string => typeof group === "string" && group !== "",
		),
		separateLimits: separateLimits(usage.separateLimits),
		resetWindows: resetWindows(usage.resetWindows),
		credits: credits(usage.credits),
		usageResetsAvailable:
			Number.isSafeInteger(resets) && (resets as number) >= 0
				? (resets as number)
				: null,
		lastCheck: parsedCheck,
		...(signedOut ? { signedOut } : {}),
	};
}

/** Standing Agent sign-out reports by credential generation (`signedOut`),
 * preserving when an agent first saw the provider refuse the sign-in. */
function signedOutReports(value: unknown): Map<string, SignedOutDetail> {
	const reports = new Map<string, SignedOutDetail>();
	for (const report of Array.isArray(value) ? value : []) {
		const record = asRecord(report);
		const generation = asRecord(record?.profile)?.credentialGeneration;
		if (!isDureDomainIdV1(generation)) continue;
		const sinceMs = epochMs(record?.signedOutAtMs);
		const detail: SignedOutDetail = {
			sinceMs,
			lastSeen: sinceMs !== null ? "login_refused" : null,
		};
		const existing = reports.get(generation);
		reports.set(
			generation,
			mergeSignedOutDetails(existing, detail) ?? detail,
		);
	}
	return reports;
}

/** Each observed login's reading by credential generation, from a
 * `provider_recovery.get` result. Null when the backend served no
 * observation, which says nothing about any login. */
export function registeredLoginReadings(
	result: Record<string, unknown>,
): Map<string, RegisteredLoginReading> | null {
	if (!Array.isArray(result.logins)) return null;
	const reports = signedOutReports(result.signedOut);
	const readings = new Map<string, RegisteredLoginReading>();
	for (const entry of result.logins) {
		const login = asRecord(entry);
		const generation = login?.credentialGeneration;
		if (!isDureDomainIdV1(generation)) continue;
		const usage = parseLoginUsage(login?.usage);
		const report = reports.get(generation);
		const signedIn =
			report !== undefined
				? false
				: typeof login?.signedIn === "boolean"
					? login.signedIn
					: null;
		const backendSignedOut = parseSignedOutDetail(login?.signedOut);
		const signedOut =
			signedIn === false
				? mergeSignedOutDetails(
						report,
						backendSignedOut,
						// Only fall back to usage.signedOut for backends that predate
						// login.signedOut so a superseded usage check never overrides a
						// newer stretch after re-sign-in.
						backendSignedOut === null && report === undefined
							? usage?.signedOut
							: null,
					)
				: null;
		const loginExpiresAtMs =
			signedIn !== false ? parseLoginExpiresAtMs(login?.loginExpiresAtMs) : null;
		readings.set(generation, {
			signedIn,
			...(signedOut ? { signedOut } : {}),
			...(loginExpiresAtMs !== null ? { loginExpiresAtMs } : {}),
			...(typeof login?.firstSetupOpen === "boolean" ? { firstSetupOpen: login.firstSetupOpen } : {}),
			...(typeof login?.providerIdentity === "string" && login.providerIdentity
				? { providerIdentity: login.providerIdentity }
				: {}),
			usage,
		});
	}
	return readings;
}

/** The groups of models a login's limits cover: every one its latest reading
 * names, and those it shows room in, where another model goes on with the
 * same login (#4621). */
export interface ModelGroups {
	readonly names: readonly string[];
	readonly withRoom: readonly string[];
}

/** Those groups around the model an agent runs. */
export interface ObservedModelGroups extends ModelGroups {
	/** The group of that model. */
	readonly own: string;
	/** The used-up ones, and when each runs again, where that is known. */
	readonly full: readonly { readonly group: string; readonly resetsAtMs?: number }[];
	readonly readAtMs: number | null;
}
