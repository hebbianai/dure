import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { beforeEach, describe, expect, it } from "vitest";
import { setLang } from "@/lib/i18n";
import type { BackendStatus } from "@/lib/platform/backendStatus";
import {
	buildErrorReportBundle,
	serializeErrorReportBundle,
} from "@/lib/platform/errorIncident";
import {
	BACKEND_LOOP_MESSAGE_KEYS,
	backendLoopNoticeMessage,
	buildBackendLoopErrorIncident,
	collectFailingBackendLoops,
	pruneDismissedLoopEntries,
	visibleBackendLoopNotice,
} from "@/lib/work/backendLoopNotice";

const EVENT_RS = resolve(
	import.meta.dirname,
	"../../../crates/dure-app/provider-runtime/src/backend_log/event.rs",
);

function rustBackgroundLoopNames(): string[] {
	const source = readFileSync(EVENT_RS, "utf8");
	const block = source.match(/BackgroundLoop\s*\{([\s\S]*?)\}/);
	if (!block) throw new Error("BackgroundLoop block not found in event.rs");
	return [...block[1].matchAll(/=>\s*"([a-z0-9_]+)"/g)].map((match) => match[1]);
}

function backend(
	profileId: string,
	failingLoops: BackendStatus["failingLoops"],
	version = "0.3.171",
): BackendStatus {
	return {
		profileId,
		remote:
			profileId === "local"
				? null
				: { host: "example.test", port: 22, user: "dure" },
		kind: "current",
		version,
		...(failingLoops && failingLoops.length > 0 ? { failingLoops } : {}),
	};
}

beforeEach(() => {
	setLang("en");
});

describe("backendLoopNotice", () => {
	it("maps every Rust BackgroundLoop variant to plain language that never exposes the raw loop name", () => {
		const rustLoops = rustBackgroundLoopNames();
		expect(rustLoops.length).toBeGreaterThanOrEqual(21);
		expect(Object.keys(BACKEND_LOOP_MESSAGE_KEYS).sort()).toEqual(
			[...rustLoops].sort(),
		);

		for (const lang of ["en", "ko"] as const) {
			setLang(lang);
			for (const loop of rustLoops) {
				const issues = collectFailingBackendLoops(
					backend("local", [
						{
							loop,
							place: "control-plane/src/lib.rs:1",
							sinceMs: 1_700_000_000_000,
						},
					]),
					[],
				);
				const notice = visibleBackendLoopNotice(issues, []);
				expect(notice).not.toBeNull();
				const message = backendLoopNoticeMessage(notice!);
				expect(message.length).toBeGreaterThan(10);
				expect(message).not.toContain("_");
				expect(message).not.toContain("work.backendLoop.");
				if (lang === "ko") {
					expect(message).toMatch(/^지금은 Dure가 .+ 수 없습니다\.$/);
				}
			}
		}
		setLang("en");
	});

	it("uses plain words for pull_requests, remote servers, multiple loops, and unknown or prototype-named loops", () => {
		const localPr = collectFailingBackendLoops(
			backend("local", [
				{
					loop: "pull_requests",
					place: "control-plane/src/pull_requests.rs:42",
					sinceMs: 1_700_000_000_000,
				},
			]),
			[],
		);
		expect(backendLoopNoticeMessage(visibleBackendLoopNotice(localPr, [])!)).toBe(
			"Dure can't watch your pull requests right now.",
		);

		for (const loop of ["future_loop", "constructor", "__proto__"]) {
			const issues = collectFailingBackendLoops(
				backend("local", [{ loop, place: null, sinceMs: 1_700_000_000_000 }]),
				[],
			);
			expect(
				backendLoopNoticeMessage(visibleBackendLoopNotice(issues, [])!),
			).toBe("Part of Dure's background work isn't running right now.");
		}

		const remoteUnknown = collectFailingBackendLoops(null, [
			backend("build-box", [
				{ loop: "future_loop", place: null, sinceMs: 1_700_000_000_000 },
				{ loop: "schedules", place: null, sinceMs: 1_700_000_000_000 },
			]),
		]);
		expect(
			backendLoopNoticeMessage(
				visibleBackendLoopNotice(remoteUnknown, [])!,
				"Build Box",
			),
		).toBe(
			"Build Box — Part of Dure's background work isn't running right now. 1 other background task isn't running.",
		);

		const many = collectFailingBackendLoops(
			backend("local", [
				{ loop: "pull_requests", place: null, sinceMs: 1_700_000_000_000 },
				{ loop: "schedules", place: null, sinceMs: 1_700_000_000_000 },
				{ loop: "storage_warning", place: null, sinceMs: 1_700_000_000_000 },
			]),
			[],
		);
		expect(backendLoopNoticeMessage(visibleBackendLoopNotice(many, [])!)).toBe(
			"Dure can't watch your pull requests right now. 2 other background tasks aren't running.",
		);

		setLang("ko");
		expect(
			backendLoopNoticeMessage(
				visibleBackendLoopNotice(remoteUnknown, [])!,
				"Build Box",
			),
		).toBe(
			"Build Box — 지금은 Dure의 백그라운드 작업 일부가 실행되지 않습니다. 다른 백그라운드 작업 1개도 실행되지 않습니다.",
		);
		expect(backendLoopNoticeMessage(visibleBackendLoopNotice(many, [])!)).toBe(
			"지금은 Dure가 풀 리퀘스트를 지켜볼 수 없습니다. 다른 백그라운드 작업 2개도 실행되지 않습니다.",
		);
		setLang("en");
	});

	it("keeps dismissals while a backend is unreachable and prunes them only after confirmed recovery", () => {
		const failing = backend("build-box", [
			{ loop: "pull_requests", place: null, sinceMs: 100 },
		]);
		const first = collectFailingBackendLoops(null, [failing]);
		const dismissed = [{ key: first[0].key, profileId: first[0].profileId }];
		expect(visibleBackendLoopNotice(first, dismissed)).toBeNull();

		// Transient unreachable must not clear the dismissal.
		const unreachable: BackendStatus = {
			profileId: "build-box",
			remote: { host: "example.test", port: 22, user: "dure" },
			kind: "unreachable",
		};
		const duringOutage = pruneDismissedLoopEntries(
			dismissed,
			null,
			[unreachable],
			[],
		);
		expect(duringOutage).toEqual(dismissed);
		expect(visibleBackendLoopNotice(first, duringOutage)).toBeNull();

		// Confirmed healthy report clears the dismissal so a future episode appears.
		const healthy = backend("build-box", []);
		const afterRecovery = pruneDismissedLoopEntries(
			duringOutage,
			null,
			[healthy],
			[],
		);
		expect(afterRecovery).toEqual([]);

		const later = collectFailingBackendLoops(null, [
			backend("build-box", [
				{ loop: "pull_requests", place: null, sinceMs: 200 },
			]),
		]);
		expect(visibleBackendLoopNotice(later, afterRecovery)?.primary.loop).toBe(
			"pull_requests",
		);
	});

	it("builds an error report naming loop, code place, and Dure version without server names or personal data", () => {
		const issues = collectFailingBackendLoops(null, [
			backend(
				"my-private-server",
				[
					{
						loop: "pull_requests",
						place: "control-plane/src/pull_requests.rs:42",
						sinceMs: 1_700_000_000_000,
					},
				],
				"0.3.171",
			),
		]);
		const incident = buildBackendLoopErrorIncident(issues, "0.3.172");
		const bundle = buildErrorReportBundle(incident, {
			app: { frontendBuildId: "0.3.172", channel: "stable" },
			createdAt: "2027-01-02T00:00:00Z",
		});
		const json = serializeErrorReportBundle(bundle);

		expect(bundle.incident.boundary).toBe("backend-loop");
		expect(bundle.incident.error.name).toBe("BackendLoopPanic");
		expect(bundle.incident.error.message).toBe(
			"Background loop pull_requests at control-plane/src/pull_requests.rs:42 keeps panicking (Dure 0.3.171)",
		);
		expect(bundle.diagnostics).toEqual([
			{
				kind: "backend_loop",
				code: "pull_requests",
				reference: "control-plane/src/pull_requests.rs:42",
			},
			{
				kind: "backend_version",
				code: "0.3.171",
			},
		]);
		expect(json).not.toContain("my-private-server");
		expect(json).not.toContain("example.test");

		// Out-of-range sinceMs falls back cleanly without throwing RangeError.
		const outOfRange = buildBackendLoopErrorIncident(
			[
				{
					...issues[0],
					sinceMs: 9_000_000_000_000_000,
				},
			],
			"0.3.172",
			"2027-01-02T00:00:00.000Z",
		);
		expect(outOfRange.occurredAt).toBe("2027-01-02T00:00:00.000Z");
	});
});
