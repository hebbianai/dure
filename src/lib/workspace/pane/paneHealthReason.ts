import { t } from "@/lib/i18n";

/** What each reason a pane's health can carry says to a person, by its code.
 * The codes are made in many places, here and in Rust; the test beside this
 * file reads them there, and fails for one without words. A word that a code
 * shares with others says no more than all of them know. */
export const PANE_HEALTH_REASON_WORDS: Readonly<Record<string, string>> = {
	transport_closed: "workspace.healthReason.connectionClosed",
	hmux_structured_upstream_closed: "workspace.healthReason.connectionClosed",
	hmux_structured_pull_ended: "workspace.healthReason.connectionClosed",

	structured_terminal_attach_retired: "workspace.healthReason.replaced",
	hmux_structured_attach_retired: "workspace.healthReason.replaced",
	hmux_structured_pull_retired: "workspace.healthReason.replaced",
	hmux_structured_upstream_retired: "workspace.healthReason.replaced",
	hmux_structured_webview_stale: "workspace.healthReason.replaced",

	hmux_structured_predecessor_detach_unconfirmed: "workspace.healthReason.olderStillOpen",
	hmux_structured_predecessor_retirement_timeout: "workspace.healthReason.olderStillOpen",
	hmux_structured_attach_retirement_timeout: "workspace.healthReason.olderStillOpen",
	hmux_structured_attach_cleanup_unconfirmed: "workspace.healthReason.olderStillOpen",
	hmux_structured_attach_abandoned: "workspace.healthReason.olderStillOpen",
	hmux_structured_uncommitted_detach_unconfirmed: "workspace.healthReason.olderStillOpen",
	hmux_structured_attach_conflict: "workspace.healthReason.olderStillOpen",
	hmux_structured_observer_conflict: "workspace.healthReason.olderStillOpen",

	controller_conflict: "workspace.healthReason.controlled",
	stale_controller_generation: "workspace.healthReason.controlled",

	structured_terminal_reattach: "workspace.healthReason.connecting",
	structured_terminal_initial_attach: "workspace.healthReason.connecting",

	automatic_reboot_recovery: "workspace.healthReason.restarting",

	first_start: "workspace.healthReason.starting",

	automatic_reboot_recovery_failed: "workspace.healthReason.notRestored",
	automatic_managed_shell_recovery_failed: "workspace.healthReason.notRestored",
	automatic_standalone_recovery_failed: "workspace.healthReason.notRestored",

	structured_terminal_attach_initial_delivery_timeout: "workspace.healthReason.noAnswer",
	hmux_structured_attach_negotiation_unconfirmed: "workspace.healthReason.noAnswer",
	hmux_structured_remote_attach_unconfirmed: "workspace.healthReason.noAnswer",
	hmux_ssh_timed_out: "workspace.healthReason.noAnswer",

	structured_terminal_attach_missing_initial_frame: "workspace.healthReason.noScreen",
	structured_terminal_delivery_not_started: "workspace.healthReason.noScreen",

	structured_terminal_attach_initial_delivery_count_invalid: "workspace.healthReason.unreadable",
	remote_hmux_catalog_receipt_invalid: "workspace.healthReason.unreadable",
	hmux_gateway_catalog_response_invalid: "workspace.healthReason.unreadable",
	hmux_ssh_output_too_large: "workspace.healthReason.unreadable",

	remote_hmux_session_not_found: "workspace.healthReason.sessionNotFound",

	remote_hmux_session_ambiguous: "workspace.healthReason.sessionAmbiguous",

	session_exited: "workspace.healthReason.sessionEnded",
	remote_hmux_session_exited: "workspace.healthReason.sessionEnded",

	identity_mismatch: "workspace.healthReason.sessionChanged",
	stale_discovery: "workspace.healthReason.sessionChanged",
	remote_hmux_session_class_mismatch: "workspace.healthReason.sessionChanged",
	remote_hmux_managed_attach_fence_missing: "workspace.healthReason.sessionChanged",
	remote_hmux_managed_attach_generation_changed: "workspace.healthReason.sessionChanged",

	unsupported_protocol_version: "workspace.healthReason.version",
	unsupported_capability: "workspace.healthReason.version",
	hmux_protocol_version_unsupported: "workspace.healthReason.version",

	authorization_denied: "workspace.healthReason.refused",
	degraded_authorization_unavailable: "workspace.healthReason.refused",
	hmux_gateway_catalog_refused: "workspace.healthReason.refused",

	pty_lost: "workspace.healthReason.terminalLost",

	resource_limit: "workspace.healthReason.limit",

	invalid_terminal_dimensions: "workspace.healthReason.size",
	platform_resize_failed: "workspace.healthReason.size",

	replay_gap: "workspace.healthReason.missedOutput",
	hmux_structured_upstream_backpressure: "workspace.healthReason.missedOutput",

	remote_hmux_host_absent: "workspace.healthReason.serverRemoved",
	remote_hmux_host_not_registered: "workspace.healthReason.serverRemoved",

	remote_hmux_host_untrusted: "workspace.healthReason.serverKey",
	hmux_ssh_host_key_rejected: "workspace.healthReason.serverKey",
	hmux_ssh_jump_host_untrusted: "workspace.healthReason.serverKey",
	hmux_ssh_host_trust_unavailable: "workspace.healthReason.serverKey",

	hmux_ssh_authentication_refused: "workspace.healthReason.signInRefused",

	remote_hmux_password_unavailable: "workspace.healthReason.signInUnusable",
	remote_hmux_key_unavailable: "workspace.healthReason.signInUnusable",
	remote_hmux_auth_invalid: "workspace.healthReason.signInUnusable",
	hmux_ssh_key_unusable: "workspace.healthReason.signInUnusable",
	hmux_ssh_agent_unavailable: "workspace.healthReason.signInUnusable",

	hmux_ssh_unreachable: "workspace.healthReason.serverUnreached",
	hmux_ssh_route_unavailable: "workspace.healthReason.serverUnreached",
	hmux_ssh_jump_host_failed: "workspace.healthReason.serverUnreached",
	hmux_ssh_route_unclear: "workspace.healthReason.serverUnreached",

	hmux_ssh_alias_lost: "workspace.healthReason.sshConfigChanged",
	hmux_ssh_alias_moved: "workspace.healthReason.sshConfigChanged",
	hmux_ssh_alias_rerouted: "workspace.healthReason.sshConfigChanged",

	remote_hmux_target_invalid: "workspace.healthReason.serverSettings",
	remote_hmux_host_id_invalid: "workspace.healthReason.serverSettings",

	hmux_ssh_algorithms_unsupported: "workspace.healthReason.sshAlgorithms",

	hmux_ssh_exec_refused: "workspace.healthReason.serverCommand",
	hmux_ssh_command_lost: "workspace.healthReason.serverCommand",
	hmux_gateway_command_failed: "workspace.healthReason.serverCommand",

	hmux_structured_attach_deadline_invalid: "workspace.healthReason.internal",
	hmux_structured_attach_failed: "workspace.healthReason.internal",
	hmux_structured_attach_invalid: "workspace.healthReason.internal",
	hmux_structured_attach_poisoned: "workspace.healthReason.internal",
	hmux_structured_attach_task_failed: "workspace.healthReason.internal",
	hmux_structured_pull_concurrent: "workspace.healthReason.internal",
	hmux_structured_record_encoding_failed: "workspace.healthReason.internal",
	hmux_structured_registry_failed: "workspace.healthReason.internal",
	hmux_structured_remote_authority_failed: "workspace.healthReason.internal",
	hmux_adapter_encoding_failed: "workspace.healthReason.internal",
	hmux_catalog_failed: "workspace.healthReason.internal",
	hmux_windows_runtime_invalid: "workspace.healthReason.internal",
	hmux_windows_runtime_unavailable: "workspace.healthReason.internal",
	hmux_gateway_catalog_request_failed: "workspace.healthReason.internal",
	hmux_ssh_runtime_unavailable: "workspace.healthReason.internal",
	hmux_ssh_not_wanted: "workspace.healthReason.internal",
	remote_hmux_home_unavailable: "workspace.healthReason.internal",
	remote_hmux_catalog_task_failed: "workspace.healthReason.internal",
	remote_hmux_known_host_task_failed: "workspace.healthReason.internal",

	managed_exited_conversation_recovery_required: "terminal.recovery.sessionEndUnconfirmed",
	agent_runtime_source_not_ended: "terminal.recovery.sessionEndUnconfirmed",

	hmux_managed_conversation_writer_conflict: "terminal.recovery.heldElsewhere",

	worktree_missing: "terminal.recovery.worktreeMissingTitle",

	session_checkout_store_busy: "terminal.recovery.resumeBusy",
};

/** Reasons that come as a sentence of the Hmux client instead of its code. */
const SENTENCES: readonly (readonly [sentence: RegExp, code: string])[] = [
	[/^Hmux transport closed/, "transport_closed"],
	[/^Hmux Host sent closed transport /, "transport_closed"],
	[/^Hmux session .* was not found/, "remote_hmux_session_not_found"],
	[/^Hmux Host selected an unsupported protocol/, "unsupported_protocol_version"],
	[/^Hmux Host did not negotiate required /, "unsupported_capability"],
];

/** The code `reason` starts with. It comes bare, before a colon and more words,
 * after an error's name, or in the Host's own refusal. */
function reasonCode(reason: string): string | undefined {
	const text = reason.replace(/^(?:\w*Error: )+/, "");
	const refusal = /^Hmux Host refused attach \((\w+)\)/.exec(text)?.[1];
	if (refusal) return refusal.replace(/(?!^)([A-Z])/g, "_$1").toLowerCase();
	return (
		/^[a-z][a-z0-9]*(?:_[a-z0-9]+)+(?![^:;\s])/.exec(text)?.[0] ??
		SENTENCES.find(([sentence]) => sentence.test(text))?.[1]
	);
}

/** The words for a pane's health `reason`, or `undefined` for one that Dure
 * has no words for. */
export function paneHealthReasonWords(reason: string): string | undefined {
	const code = reasonCode(reason);
	if (!code) return undefined;
	const known = [code, code.replace(/^hmux_/, "")].find((name) =>
		Object.keys(PANE_HEALTH_REASON_WORDS).includes(name),
	);
	return known && t(PANE_HEALTH_REASON_WORDS[known]);
}
