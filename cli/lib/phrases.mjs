// Short phrases more than one command prints.

import { basename, dirname } from "node:path";

/** How long ago, coarsely: "just now", "12m ago", "5h ago", "3d ago". */
export function ageAgo(milliseconds) {
  const minutes = Math.floor(Math.max(0, milliseconds) / 60_000);
  if (minutes < 1) return "just now";
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.floor(minutes / 60);
  return hours < 48 ? `${hours}h ago` : `${Math.floor(hours / 24)}d ago`;
}

/** A repository named by its shared Git directory, shown as its folder. */
export function repositoryDisplay(repository) {
  return basename(repository) === ".git" ? dirname(repository) : repository;
}
