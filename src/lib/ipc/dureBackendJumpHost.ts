// Where a backend profile's route through jump hosts stopped (#2458), as the
// route command reports it (`hmux ssh-route-stdio`) and the transport passes it on
// in an error's details. A transport or an Hmux that predates it says nothing,
// and the backend then reads only as out of reach.

import { asRecord } from "@/lib/payloadGuards";

/** Why a route did not get past a jump host: `JumpHostFailure` in
 * hmux-ssh-transport, which reads it from what `ssh` says there. */
const JUMP_HOST_FAILURES = [
	"refused",
	"timedOut",
	"notFound",
	"untrusted",
	"hostKey",
	"signIn",
	"other",
] as const;

/** `unclear`: it stopped on the way, and nothing proves whether at a jump host
 * or at the server. */
export type FailedJumpHost =
	| {
			/** As the person's SSH config writes it. */
			readonly name: string;
			readonly failure: (typeof JUMP_HOST_FAILURES)[number];
	  }
	| { readonly failure: "unclear" };

const MAX_NAME_LENGTH = 512;

/** The failed jump host `value` holds, or undefined for none that can be
 * shown. A failure this app has no words for reads as `other`. */
export function parseFailedJumpHost(value: unknown): FailedJumpHost | undefined {
	const jumpHost = asRecord(value);
	const name = jumpHost?.name;
	const failure = jumpHost?.failure;
	if (failure === "unclear") return { failure };
	if (
		typeof name !== "string" ||
		name === "" ||
		name.length > MAX_NAME_LENGTH ||
		typeof failure !== "string"
	)
		return undefined;
	return {
		name,
		failure: JUMP_HOST_FAILURES.find((known) => known === failure) ?? "other",
	};
}

/** The route's code where no machine could be named. */
const UNCLEAR_ROUTE_CODE = "hmux_ssh_route_unclear";

/** Where the route of each failed request stopped. An error and its details go
 * on to stored failures, other windows and logs, and the names in the person's
 * SSH config are only for the screen that asks here. */
const stoppedAt = new WeakMap<object, FailedJumpHost>();

/** The jump host a transport error's `details` tell of, if its route stopped on
 * the way. */
export function failedJumpHostIn(
	details: Record<string, unknown> | undefined,
): FailedJumpHost | undefined {
	return details?.routeCode === UNCLEAR_ROUTE_CODE
		? { failure: "unclear" }
		: parseFailedJumpHost(details?.jumpHost);
}

/** Keeps the jump host `details` tell of for `error`, and returns them without
 * it. */
export function detailsWithoutJumpHost(
	error: object,
	details: Record<string, unknown> | undefined,
): Record<string, unknown> | undefined {
	const jumpHost = failedJumpHostIn(details);
	if (jumpHost) stoppedAt.set(error, jumpHost);
	if (!details || !("jumpHost" in details)) return details;
	const { jumpHost: _, ...rest } = details;
	return rest;
}

/** Where the route of the request that failed with `error` stopped, if it was
 * on the way. */
export function failedJumpHostOf(error: unknown): FailedJumpHost | undefined {
	return typeof error === "object" && error !== null
		? stoppedAt.get(error)
		: undefined;
}
