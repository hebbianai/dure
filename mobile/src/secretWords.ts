/** The native sheets use the same catalog as Work. */
export function sheetWords(t: (key: string) => string, language: string) {
	return {
		title: t("talk.secret.title"), label: t("talk.secret.label"), visible: t("talk.secret.visible"),
		language, once: t("team.secret.once"), until: t("team.secret.until"), restart: t("team.secret.restart"),
		onceFor: t("team.secret.onceFor"), untilAny: t("team.secret.untilAny"), untilFor: t("team.secret.untilFor"),
		invalidTime: t("team.secret.invalidTime"), giveUntil: t("team.secret.giveUntil"),
		giveUntilThen: t("team.secret.giveUntilThen"), giveOnce: t("team.secret.give"),
		cancel: t("chat.queue.cancel"), close: t("common.close"), placeholder: t("talk.secret.value"),
		unprotected: t("talk.secret.unprotected"),
		recording: t("talk.secret.recording"),
		elsewhere: t("team.secret.elsewhere"), elsewhereUnnamed: t("team.secret.elsewhereUnnamed"),
		valueShort: t("team.secret.valueShort"), valueLong: t("team.secret.valueLong"),
		valueLines: t("team.secret.valueLines"), valueControl: t("team.secret.valueControl"),
		permission: t("talk.secret.permission"), full: t("talk.secret.full"), settled: t("talk.secret.settled"),
		command: t("team.secret.as"), folder: t("team.secret.in"),
	};
}
