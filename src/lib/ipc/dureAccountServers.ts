// The MCP servers a person added in one account, and copying one to another
// (#2557). This computer's backend alone is asked. It names a server, what it
// runs and where it holds values, and never says a value.
import {
	createDureBackendRequester,
	DureBackendRequestError,
} from "@/lib/ipc/dureBackend";
import { t } from "@/lib/i18n";
import { asRecord } from "@/lib/payloadGuards";

/** A program with how many arguments it gets, or an address's host. The text
 * is empty when something else could be in its place. */
type AccountServerRuns =
	| { readonly kind: "command"; readonly text: string; readonly argumentCount: number }
	| { readonly kind: "address"; readonly text: string };

export interface AccountServer {
	readonly name: string;
	readonly runs: AccountServerRuns;
	/** Where it holds values that may be secret: the setting, empty when that
	 * has no plain name, and the names in it. */
	readonly secretPlaces: readonly {
		readonly place: string;
		readonly names: readonly string[];
	}[];
	readonly revision: string;
}

const OUTCOMES = ["copied", "already_there", "changed", "not_written"] as const;
export type AccountServerOutcome = (typeof OUTCOMES)[number];

/** The account the servers are in, and the one they may go to. */
export interface AccountServersBetween {
	readonly provider: string;
	readonly from: string;
	readonly to?: string;
}

const requester = () =>
	createDureBackendRequester({
		profileId: "local",
		invalidResponseCode: "account_servers_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "account_servers_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "account_servers_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});

const texts = (value: unknown): value is string[] =>
	Array.isArray(value) && value.every((it) => typeof it === "string");

function parseRuns(value: unknown): AccountServerRuns | undefined {
	const runs = asRecord(value);
	const text = runs?.text;
	if (typeof text !== "string") return undefined;
	if (runs?.kind === "address") return { kind: "address", text };
	const count = runs?.argumentCount;
	return runs?.kind === "command" && Number.isSafeInteger(count)
		? { kind: "command", text, argumentCount: count as number }
		: undefined;
}

function parseServer(value: unknown): AccountServer | undefined {
	const server = asRecord(value);
	const runs = parseRuns(server?.runs);
	const places = server?.secretPlaces;
	if (
		typeof server?.name !== "string" ||
		typeof server.revision !== "string" ||
		!runs ||
		!Array.isArray(places)
	)
		return undefined;
	const secretPlaces = places.map((it) => asRecord(it)).map((it) =>
		typeof it?.place === "string" && texts(it.names)
			? { place: it.place, names: it.names }
			: undefined,
	);
	return secretPlaces.every((it) => it !== undefined)
		? { name: server.name, revision: server.revision, runs, secretPlaces }
		: undefined;
}

function answered<T>(
	result: unknown,
	parse: (value: unknown) => T | undefined,
): T[] {
	const answer = asRecord(result);
	const servers = Array.isArray(answer?.servers)
		? answer.servers.map(parse)
		: [undefined];
	if (answer?.schemaVersion !== 1 || servers.includes(undefined))
		throw new DureBackendRequestError(
			"account_servers_response_invalid",
			t("ipc.dureRun.invalidResponse"),
			{ kind: "contract" },
		);
	return servers as T[];
}

const body = ({ provider, from, to }: AccountServersBetween) => ({
	schemaVersion: 1,
	providerId: provider,
	fromCredentialId: from,
	...(to === undefined ? {} : { toCredentialId: to }),
});

/** The servers of an account's own, without those `to` has as well. */
export async function listAccountServers(
	between: AccountServersBetween,
): Promise<AccountServer[]> {
	const { result } = await requester()(
		"provider_credential_profile.servers.list",
		body(between),
	);
	return answered(result, parseServer);
}

/** Copies servers as they were shown, with their values, and says what became
 * of each. */
export async function copyAccountServers(
	between: AccountServersBetween & { readonly to: string },
	servers: readonly AccountServer[],
): Promise<{ name: string; outcome: AccountServerOutcome }[]> {
	const { result } = await requester()(
		"provider_credential_profile.servers.copy",
		{
			...body(between),
			servers: servers.map(({ name, revision }) => ({ name, revision })),
		},
	);
	return answered(result, (value) => {
		const copied = asRecord(value);
		const outcome = OUTCOMES.find((it) => it === copied?.outcome);
		return typeof copied?.name === "string" && outcome
			? { name: copied.name, outcome }
			: undefined;
	});
}
