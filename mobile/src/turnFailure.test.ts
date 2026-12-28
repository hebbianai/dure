import { afterEach, describe, expect, it, vi } from "vitest";
import {
	presentTurnFailure,
	TURN_FAILURE_REASONS,
	turnFailureCopyKeys,
	turnFailureRowCopy,
	type TurnFailureReason,
} from "@/lib/agents/chat/turnFailureReason";
import type { TurnFailureRecord } from "@/lib/agents/chat/turnFailureRecord";
import { DELIVERY_UNCONFIRMED_CODE } from "@/lib/agents/chat/unconfirmedDelivery";
import { recentKey } from "@/lib/team/recentConversations";
import { OPEN_TALK, workFixture } from "../qa/workFixture";
import { renderHomeScreen } from "./censusView";
import { limitedPlace } from "./chatOnlyScreen";
import { t } from "./i18n";
import { en } from "./locales/en";
import { ko } from "./locales/ko";
import { DEFAULT_SETTINGS_PREFERENCES, type ResolvedLanguage, saveSettingsPreferences } from "./settingsPreferences";
import { renderTalkAsk, talkAsk } from "./talkAsk";
import { projectWork } from "./workList";

const catalogs = { en, ko } satisfies Record<ResolvedLanguage, Record<string, string>>;
const actions = { open: vi.fn(), pair: vi.fn(), settings: vi.fn(), refresh: vi.fn(), hold: vi.fn() };
const now = Date.now();

afterEach(() => saveSettingsPreferences(DEFAULT_SETTINGS_PREFERENCES));

function draw(turnFailure?: TurnFailureRecord, atLimit = false) {
	const listing = workFixture(false, now, { "login-fix": { state: "error", settled: "chat", turnFailure, atLimit: atLimit || undefined } });
	const presentation = listing.hubs.flatMap((hub) => hub.sessions).find((row) => row.session_id === "s-login-fix")?.presentation;
	const row = (talk: boolean) => renderHomeScreen(talk ? listing : { ...listing, said: [] }, actions)
		.querySelector('[data-session-id="s-login-fix"] .work-row__words')?.textContent;
	const card = talkAsk(projectWork(listing).list, recentKey(OPEN_TALK.hub, OPEN_TALK.conversation));
	const node = card && renderTalkAsk(card, {}, { ...actions, switchAccount: () => vi.fn(), retryTurn: vi.fn() });
	return {
		row: row(true), alone: row(false),
		place: limitedPlace("Laptop", presentation, now),
		why: node?.querySelector("[role=status]")?.textContent,
		buttons: [...(node?.querySelectorAll("button") ?? [])].map((button) => button.textContent),
	};
}

describe.each(Object.keys(catalogs) as ResolvedLanguage[])("Work and the agent's screen in %s", (language) => {
	it("translates every desktop row and sentence, including refined causes", () => {
		const catalog = catalogs[language];
		for (const key of turnFailureCopyKeys()) {
			expect(catalog[key]?.trim(), key).toBeTruthy();
			expect(catalog[key]).not.toBe(key);
		}
	});

	it("uses Turn failed for older computers and future reasons", () => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		const fallback = language === "en" ? "Turn failed" : "응답 실패";
		for (const wire of [undefined, { reason: "new_internal_token", status: 503 }, { reason: "constructor" }]) {
			expect(draw(wire)).toEqual({
				row: fallback, alone: fallback, place: `${fallback} · Laptop`,
				why: fallback, buttons: [t("talk.openChat")],
			});
		}
	});

	it("does not offer a retry for a delivery nobody confirmed", () => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		expect(draw({ reason: "provider_error", error: DELIVERY_UNCONFIRMED_CODE })).toMatchObject({
			row: t("work.conversations.deliveryUnconfirmed"),
			why: t("ipc.agentConversation.deliveryUnconfirmed"),
			buttons: [t("talk.openChat")],
		});
	});

	const cases: (TurnFailureRecord & { reason: TurnFailureReason })[] = [
		...TURN_FAILURE_REASONS.map((reason) => ({ reason })),
		{ reason: "usage_limit", error: "model_quota_exhausted" },
		{ reason: "provider_error", status: 404 }, { reason: "provider_error", error: "invalid_request" },
		{ reason: "provider_error", error: "server_error" }, { reason: "provider_error", status: 503 },
		{ reason: "provider_error", error: "overloaded" }, { reason: "provider_error", requiredRuntimeVersion: "2.1" },
	];
	it.each(cases)("uses the desktop reason for %j before any timeline read", (wire) => {
		saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
		const { reason, error = null, status = null, requiredRuntimeVersion = null } = wire;
		const cause = { error, status, requiredRuntimeVersion, words: null };
		const failure = presentTurnFailure(reason, cause);
		const row = t(turnFailureRowCopy(reason, cause));
		const change = failure.recoveries.includes("switch_account");
		expect(draw(wire, failure.atLimit)).toEqual({
			row, alone: row, place: `${row} · Laptop`, why: t(failure.copy),
			buttons: [...(change ? [t("account.action")] : []), t("talk.openChat")],
		});
	});
});
