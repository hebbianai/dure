import { describe, expect, it } from "vitest";
import { stopMayNotHaveReached } from "@/lib/agents/sshHostUnreached";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import { PaneCommandError } from "@/lib/workspace/pane/paneCommandError";

const backend = (code: string, details?: Record<string, unknown>) =>
	new DureBackendRequestError(
		code,
		"could not be reached",
		{ kind: "transport" },
		details,
	);

describe("whether a stop may not have reached its server", () => {
	it.each([
		backend("backend_transport_ssh_failed"),
		backend("backend_transport_ssh_route_failed"),
		backend("backend_transport_timeout"),
		"hmux_ssh_unreachable: could not reach build:22 over SSH: refused",
		"hmux_ssh_timed_out: the SSH transport gave up",
		"hmux_ssh_jump_host_failed: the jump host didn't answer in time",
		// Refused before anything was dialled, as no key is trusted (#4297).
		backend("backend_transport_host_key_not_pinned"),
		"remote_hmux_host_untrusted: build has no enrolled known_hosts key",
		new Error("remote_hmux_host_untrusted"),
		// The one path without a code: the command was never sent.
		"could not reach build:22 over SSH: Connection refused",
	])("asks the server after %s", (error) => {
		expect(stopMayNotHaveReached(error)).toBe(true);
	});

	it.each([
		// The server's sshd answered: no Dure is there.
		backend("backend_transport_ssh_failed", { gateway: "notFound" }),
		backend("backend_transport_unavailable"),
		backend("backend_transport_eof"),
		backend("backend_transport_queue_timeout"),
		backend("backend_transport_jump_host_untrusted"),
		backend("backend_transport_ssh_route_unresolved"),
		backend("backend_request_deadline_exceeded"),
		backend("some_new_code"),
		"hmux_ssh_host_key_rejected: build offered a key that could not be reached",
		"hmux_ssh_authentication_refused: refused",
		"hmux_ssh_route_unclear: it stopped on the way",
		"ssh_exec_timeout",
		"ssh_exec_connection_lost: gone",
		"session_checkout_failed: hmux_ssh_unreachable: gone",
		new PaneCommandError("pane_changed", "SSH host scope changed"),
		// Words alone never decide.
		new Error("hmux_ssh_unreachable: could not be reached"),
		new Error("the log says remote_hmux_host_untrusted"),
		undefined,
	])("asks nothing after %s", (error) => {
		expect(stopMayNotHaveReached(error)).toBe(false);
	});
});
