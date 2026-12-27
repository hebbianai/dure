// Reads a backend's switch records for account-switch-records.mjs (#2675).
import { hasTable, inSnapshot } from "../../../cli/lib/backend-records.mjs";
import { readTransition, turnWindows } from "./account-switch-records.mjs";

/**
 * The transitions requested or changed since `sinceMs`, oldest first, and for
 * each committed switch to a Chat whether its agent finished a turn on its new
 * login (`finished`; absent when the store keeps no Chat turns). One read
 * transaction, so every query sees the same moment of a live store.
 */
export function readSwitchRecords(store, sinceMs) {
  return inSnapshot(store, () => readInSnapshot(store, sinceMs));
}

function readInSnapshot(store, sinceMs) {
  if (!hasTable(store, "agent_runtime_transitions")) {
    throw new Error("this store holds no switch records (no agent_runtime_transitions table)");
  }
  const rows = store.prepare(`
    SELECT operation_id, agent_id, state, record_json, created_at_ms, updated_at_ms
    FROM agent_runtime_transitions
    WHERE created_at_ms >= ? OR updated_at_ms >= ?
    ORDER BY created_at_ms, operation_id
  `).all(sinceMs, sinceMs);
  const read = rows.map(readTransition);
  const transitions = read.filter((transition) => !transition.unreadable);
  const finished = new Map();
  if (hasTable(store, "agent_timeline_rows") && hasTable(store, "agent_interaction_sessions")) {
    const turn = store.prepare(`
      SELECT 1 FROM agent_timeline_rows AS row
      JOIN agent_interaction_sessions AS session USING (interaction_session_id)
      WHERE session.agent_id = ? AND row.created_at_ms > ? AND row.created_at_ms < ?
        AND json_extract(row.body_json, '$.type') = 'lifecycle'
        AND json_extract(row.body_json, '$.state') = 'turn_completed'
      LIMIT 1
    `);
    for (const [operation, window] of turnWindows(transitions)) {
      finished.set(operation, turn.get(window.agent, window.afterMs, window.beforeMs) !== undefined);
    }
  }
  return { transitions, finished, unreadable: read.length - transitions.length };
}
