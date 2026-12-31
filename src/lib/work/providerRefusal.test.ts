import { expect, it } from "vitest";
import { t } from "@/lib/i18n";
import { momentLabel } from "@/lib/ui/moment";
import { kindRefusalLabels, loginReason, refusalRows, refusalSummary, manualLogin } from "./providerRefusal";

const login = { providerId: "codex", executionProfile: { kind: "provider_default" as const } };
const full = (resetsAtMs: number | null) => ({
	...login, reason: "limit", limit: { window: "weekly" as const, resetsAtMs },
});
const now = 100_000_000;
const nextRoomAtMs = now + 3_600_000;
const later = nextRoomAtMs + 60_000;

it("only carries a confirmed reset into the kind preview while it is current", () => {
	const refusal = { logins: [full(later), full(nextRoomAtMs)], nextRoomAtMs };
	expect(kindRefusalLabels(refusal, now)).toEqual({
		pill: t("work.launch.noRoom"),
		preview: t("work.launch.noRoomUntil", { time: momentLabel(nextRoomAtMs, now) }),
	});
	const blocked = { pill: t("work.launch.cannotStart"), preview: t("work.launch.cannotStart") };
	expect(kindRefusalLabels(refusal, nextRoomAtMs)).toEqual(blocked);
	expect(kindRefusalLabels({ logins: [full(null)] }, now)).toEqual(blocked);
	expect(kindRefusalLabels({ logins: [full(nextRoomAtMs), full(null)], nextRoomAtMs }, now)).toEqual(blocked);
	expect(kindRefusalLabels({ logins: [full(nextRoomAtMs)] }, now)).toEqual(blocked);
	expect(kindRefusalLabels({ ...refusal, services: [{ providerId: "west", reason: "not_listed" }] }, now))
		.toEqual(blocked);
	expect(kindRefusalLabels({ logins: [{ ...login, reason: "unsupported" }] }, now)).toEqual(blocked);
});

it("gives the first reset in the headline only when every login is known full until then", () => {
	expect(refusalSummary({ logins: [full(later), full(nextRoomAtMs)], nextRoomAtMs }, now))
		.toBe(t("work.new.providerAllFull", { time: momentLabel(nextRoomAtMs, now) }));
	for (const other of [full(null), full(now - 1), { ...login, reason: "paid" }, { ...login, reason: "unknown" }]) {
		expect(refusalSummary({ logins: [full(nextRoomAtMs), other], nextRoomAtMs }, now))
			.toBe(t("work.new.providerNoRoom"));
	}
	expect(refusalSummary({ logins: [full(nextRoomAtMs)], nextRoomAtMs }, later))
		.toBe(t("work.new.providerNoRoom"));
	expect(refusalSummary({ logins: [], nextRoomAtMs }, now)).toBe(t("work.new.providerNoRoom"));
});

it("allows a deliberate start only on an identified paid or unreadable login", () => {
	for (const reason of ["unconfirmed", "limit", "signed_out", "unsupported", "not_installed"])
		expect(manualLogin({ ...login, reason })).toBeUndefined();
	for (const reason of ["paid", "unknown"]) {
		expect(manualLogin({ ...login, reason })?.profile).toEqual(login.executionProfile);
		expect(manualLogin({ ...login, reason, executionProfile: {
			kind: "credential_reference", reference_id: "qa",
		} })).toBeUndefined();
	}
});

it("explains unfinished first setup without offering a start", () => {
	const setup = { ...login, providerId: "antigravity", reason: "first_setup_open" };
	expect(loginReason(setup, now)).toBe(t("work.new.providerFirstSetup"));
	expect(refusalRows([setup], now)[0].pick).toBeUndefined();
});

it("orders full accounts by the next known reset after the manual choices", () => {
	const paid = { ...login, reason: "paid" };
	const logins = [full(null), full(later), paid, full(nextRoomAtMs)];
	expect(refusalRows(logins, now).map(({ login }) => login))
		.toEqual([paid, full(nextRoomAtMs), full(later), full(null)]);
});
