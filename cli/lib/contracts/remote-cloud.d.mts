export function remoteCloudSession(place: unknown, page: unknown): {
  provider: "antigravity";
  status: "starting" | "blocked" | "waiting_owner" | "sent" | "working" | "stop_requested" | "unconfirmed" | "result" | "canceled";
  message: string;
  projectName?: string;
} | undefined;
