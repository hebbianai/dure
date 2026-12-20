export declare const SESSION_QUERY_SCHEMA_VERSION: 1;
export declare const MAX_SESSIONS_LIST_ITEMS: 128;
export declare function parseSessionsListResult(
  result: unknown,
):
  | { sessions: unknown[]; omittedCount: number }
  | { error: "dure_session_backend_payload_invalid" };
