import { t, tAround } from "@/lib/i18n";

/** A server's or an agent's name as Update agents writes it: whole, moved to
 * the next line rather than broken at its hyphens or dots, and broken only
 * where the name alone is wider than its line. */
export function WholeName({ name }: { name: string }) {
	return (
		<span className="inline-block max-w-full [overflow-wrap:anywhere]">
			{name}
		</span>
	);
}

/** `key`'s sentence with `server` in its `{server}` slot, kept whole. */
export function ServerSentence({
	messageKey,
	server,
	vars,
}: {
	messageKey: string;
	server: string;
	vars?: Record<string, string | number>;
}) {
	const [before, after] = tAround(messageKey, "server", vars);
	return (
		<>
			{before}
			<WholeName name={server} />
			{after}
		</>
	);
}

/** What stands where a line would claim every agent while servers with
 * agents weren't checked: the server's name, or how many. */
export function UncheckedServers({ names }: { names: readonly string[] }) {
	const [server] = names;
	return names.length === 1 && server !== undefined ? (
		<ServerSentence messageKey="agents.update.uncheckedOne" server={server} />
	) : (
		t("agents.update.uncheckedMany", { count: names.length })
	);
}
