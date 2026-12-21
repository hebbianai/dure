import type { DurePluginPermissionSnapshot } from "@/lib/ipc/plugins";

export function pluginPermissionReviewFixture(
	planDigest: string,
	reviewedPlanDigest: string | null,
): DurePluginPermissionSnapshot["review"] {
	return {
		current: {
			schema_version: 2,
			plan_digest: planDigest,
			entries: [],
			projection_digest: `sha256:${"f".repeat(64)}`,
		},
		comparison: reviewedPlanDigest
			? {
					status: "matches_reviewed_projection",
					reviewed_plan_digest: reviewedPlanDigest,
				}
			: { status: "no_reviewed_plan" },
	};
}

/** A permission record for one plugin in one workspace, approved unless
 * `decision` says otherwise. */
export function pluginPermissionSnapshotFixture(
	pluginId: string,
	recordRevision: string,
	decision: DurePluginPermissionSnapshot["decision"] = "approve",
	workspaceIdentity = `sha256:${"b".repeat(64)}`,
): DurePluginPermissionSnapshot {
	const approved = decision === "approve";
	return {
		plan: {
			schema_version: 2,
			identity: {
				plugin_id: pluginId,
				publisher: "dure",
				version: "0.2.0",
			},
			authority: {
				authority: "dure.release",
				catalog_snapshot_sha256: `sha256:${"a".repeat(64)}`,
			},
			workspace_identity: workspaceIdentity,
			catalog_selection: {
				source_id: "dure.bundled",
				candidate_id: "dure.beads.bundled",
			},
			applied_policy_digest: `sha256:${"c".repeat(64)}`,
			negotiated_host_api_version: 2,
			activation: [],
			contributions: [],
			ignored_optional_contributions: [],
			agent_integrations: [],
			ignored_optional_agent_integrations: [],
			permissions: [],
			digest: `sha256:${"d".repeat(64)}`,
		},
		review: pluginPermissionReviewFixture(
			`sha256:${"d".repeat(64)}`,
			`sha256:${"d".repeat(64)}`,
		),
		record_revision: recordRevision,
		decision_revision: approved ? "1" : "2",
		enablement_epoch: recordRevision,
		decision,
		reviewed_plan_digest: `sha256:${"d".repeat(64)}`,
		plan_comparison: "matches_reviewed_plan",
		enabled: approved,
	};
}
