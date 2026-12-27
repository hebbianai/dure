export function claudeCloudSession(place: unknown, page: unknown): {
  provider: "claude";
  delivery: "sent" | "queued";
  status: "working" | "result" | "sent";
  url: string;
  stop: string;
  result?: string;
} | undefined;
