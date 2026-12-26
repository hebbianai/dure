import type { GitCheckoutInstanceV1 } from "./git-checkout-identity.mjs";

interface SelectedCheckout {
  instance: GitCheckoutInstanceV1;
  branch: string;
  base_commit_sha: string;
}

export function canResumeCloud(providerId: string): boolean;
export function validCloudEnvironment(providerId: string, id: unknown): boolean;
export function validWorktree(value: unknown, options?: { allowUnresolvedBase?: boolean; allowCloud?: boolean }): boolean;
export function selectedCheckoutReference(worktree: SelectedCheckout): {
  canonicalPath: string;
  gitCommonDir: string;
  gitDir: string;
  branch: string;
  head: string;
};
export function checkoutRegistrationMatches(worktree: SelectedCheckout, registration: unknown): boolean;
export function validBranch(value: unknown): value is string;
export function sanitizeWorktreeSegment(segment: string): string;
export function worktreeDirectoryName(branch: string): string;
