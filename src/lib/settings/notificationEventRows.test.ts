import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { currentLang, setLang, t } from "@/lib/i18n";
import { notificationEventRows } from "./notificationEventRows";
import { DEFAULT_NOTIFY_PREFS } from "./notifyPrefs";

const messages = "An agent answers you or sends you a message, or a teammate writes to you or mentions you. Turning this off also stops agents' messages on your phone.";
const sessions = "A session or a terminal ends, or a background terminal rings its bell.";

describe("notification event rows", () => {
	const previous = currentLang();
	beforeEach(() => setLang("en"));
	afterEach(() => setLang(previous));

	it.each([
		[true, true, true, messages, sessions],
		[true, false, true, "Only agents' messages.", "Only when a session or a terminal ends."],
		[false, true, true, "Only teammates' messages and mentions.", "Only a terminal's bell."],
		[false, false, false, messages, sessions],
	] as const)("shows and toggles pairs saved as %s and %s", (first, second, checked, messageLine, sessionLine) => {
		const rows = notificationEventRows({
			...DEFAULT_NOTIFY_PREFS,
			agentMessage: first,
			teamMessages: second,
			agentExited: first,
			terminalBell: second,
		}, true);
		expect(rows.map(row => t(row.title))).toEqual(["Needs you", "Messages", "Sessions and terminals"]);
		const [, message, session] = rows;
		expect(message.checked).toBe(checked);
		expect(t(message.desc)).toBe(messageLine);
		expect(message.patch(!message.checked)).toEqual({ agentMessage: !checked, teamMessages: !checked });
		expect(session.checked).toBe(checked);
		expect(t(session.desc)).toBe(sessionLine);
		expect(session.patch(!session.checked)).toEqual({ agentExited: !checked, terminalBell: !checked });
	});

	it.each([true, false])("ignores hidden team messages when agent messages are %s", (agentMessage) => {
		const [needs, message] = notificationEventRows({
			...DEFAULT_NOTIFY_PREFS, approvalRequired: false, agentMessage, teamMessages: !agentMessage,
		}, false);
		expect(needs.checked).toBe(false);
		expect(t(needs.desc)).toBe("An agent waits for your approval or answer, or its account has to be signed in again.");
		expect(needs.patch(true)).toEqual({ approvalRequired: true });
		expect(message.checked).toBe(agentMessage);
		expect(t(message.desc)).toBe("An agent answers you or sends you a message. Turning this off also stops agents' messages on your phone.");
		expect(message.patch(!message.checked)).toEqual({ agentMessage: !agentMessage });
	});
});
