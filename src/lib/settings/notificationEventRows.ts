import type { NotifyPrefs } from "./notifyPrefs";

/** A mixed pair keeps its saved choices until the person switches the row. */
export function notificationEventRows(prefs: NotifyPrefs, teamShown: boolean) {
	const { agentMessage, teamMessages, agentExited, terminalBell } = prefs;
	return [
		{
			title: "agents.nextUp.needsYou",
			desc: "settings.notifications.event.needsYou.desc",
			checked: prefs.approvalRequired,
			patch: (value: boolean) => ({ approvalRequired: value }),
		},
		{
			title: "settings.notifications.event.messages.title",
			desc: !teamShown
				? "settings.notifications.event.messages.desc"
				: agentMessage === teamMessages
					? "settings.notifications.event.messages.descWithTeam"
					: agentMessage
						? "settings.notifications.event.messages.agentsOnly"
						: "settings.notifications.event.messages.teamOnly",
			checked: agentMessage || (teamShown && teamMessages),
			patch: (value: boolean) => teamShown
				? { agentMessage: value, teamMessages: value }
				: { agentMessage: value },
		},
		{
			title: "settings.notifications.event.sessions.title",
			desc: agentExited === terminalBell
				? "settings.notifications.event.sessions.desc"
				: agentExited
					? "settings.notifications.event.sessions.endedOnly"
					: "settings.notifications.event.sessions.bellOnly",
			checked: agentExited || terminalBell,
			patch: (value: boolean) => ({ agentExited: value, terminalBell: value }),
		},
	];
}
