// Abuse limits of the push service (#660): token buckets in bounded maps.
//
// A bucket that is full holds nothing a fresh one would not, so only full
// buckets are ever evicted. When a map is full of buckets that are still
// draining, a new key is refused rather than let it erase someone's limit.
import { isIP } from "node:net";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/**
 * `capacity` tokens per key, one more every `refillMs`. `check` and `take`
 * answer 0 when the request may go ahead, otherwise the seconds to wait.
 * The last `reserve` tokens are kept for requests marked `priority`, so they
 * are also the first a refill restores.
 */
export function createBuckets({ capacity, refillMs, reserve = 0, maxKeys = 100_000, now = Date.now }) {
  const buckets = new Map();
  const level = (bucket, at) => Math.min(capacity, bucket.tokens + (at - bucket.at) / refillMs);
  const wait = (tokens) => Math.max(1, Math.ceil(((1 - tokens) * refillMs) / 1000));
  const room = (at) => {
    if (buckets.size < maxKeys) return true;
    for (const [key, bucket] of buckets) if (level(bucket, at) >= capacity) buckets.delete(key);
    return buckets.size < maxKeys;
  };
  const check = (key, { priority = false } = {}) => {
    const at = now();
    const bucket = buckets.get(key);
    if (!bucket && !room(at)) return Math.ceil(refillMs / 1000);
    const tokens = (bucket ? level(bucket, at) : capacity) - (priority ? 0 : reserve);
    return tokens >= 1 ? 0 : wait(tokens);
  };
  return {
    check,
    take(key, options) {
      const delay = check(key, options);
      if (delay) return delay;
      const at = now();
      const bucket = buckets.get(key);
      buckets.set(key, { tokens: (bucket ? level(bucket, at) : capacity) - 1, at });
      return 0;
    },
    get size() { return buckets.size; },
  };
}

/**
 * The key a client address is limited under: an IPv4 address as it is, an
 * IPv6 address by its /64, which one subscriber holds whole, so rotating
 * addresses inside it gains nothing.
 */
export function clientKey(address) {
  const value = String(address).trim().replace(/%.*$/, "");
  const mapped = /^::ffff:(\d{1,3}(?:\.\d{1,3}){3})$/i.exec(value);
  if (mapped) return mapped[1];
  if (isIP(value) !== 6) return value.slice(0, 64);
  const [head, tail] = value.split("::");
  // An embedded IPv4 address stands for the last two groups.
  const groups = (part) => (part ? part.split(":").flatMap((group) => (group.includes(".") ? ["0", "0"] : [group])) : []);
  const left = groups(head);
  const right = groups(tail);
  const all = tail === undefined ? left : [...left, ...Array(8 - left.length - right.length).fill("0"), ...right];
  return `${all.slice(0, 4).map((group) => Number.parseInt(group, 16).toString(16)).join(":")}::/64`;
}

/** The messages one phone token is sent a day. */
export const MESSAGES_PER_DAY = 100;

/** Takes one token from every `[buckets, key, options]` or from none. */
export function charge(...claims) {
  const delay = Math.max(0, ...claims.map(([buckets, key, options]) => buckets.check(key, options)));
  if (delay) return delay;
  for (const [buckets, key, options] of claims) buckets.take(key, options);
  return 0;
}

/**
 * The service's limits. Those keyed by a client address apply before
 * anything is verified; the rest are created only for a verified computer,
 * phone key or token, so forged requests cannot fill them.
 */
export function createLimits({ now = Date.now } = {}) {
  const per = (count, period, maxKeys) => createBuckets({ capacity: count, refillMs: period / count, maxKeys, now });
  return {
    /** Per client address. */
    failures: per(30, MINUTE, 20_000),
    registers: per(30, MINUTE, 20_000),
    challengeStarts: per(10, HOUR, 20_000),
    /** One key: every challenge alert the service sends. */
    challenges: per(1200, HOUR, 1),
    /** Per verified computer. */
    hubRegisters: per(10, MINUTE),
    /** Per token: challenge alerts. */
    tokenChallengesHour: per(3, HOUR),
    tokenChallengesDay: per(10, DAY),
    /**
     * Alerts, each keeping a reserve that only approvals spend. Per token: 300
     * a day, the last 50 kept. Per proven binding and computer, so one
     * computer cannot spend another's: a burst of 10 refilling one a minute,
     * and 5 more kept.
     */
    tokenSends: createBuckets({ capacity: 300, refillMs: DAY / 300, reserve: 50, now }),
    hubSends: createBuckets({ capacity: 10 + 5, refillMs: MINUTE, reserve: 5, now }),
    /**
     * Agents' and commands' messages (`dure notify`), per token: 100 a day,
     * in a bucket of their own. They spend nothing above, so however many a
     * computer sends, the phone's approvals and finished turns are not held
     * back (#1246 S3).
     */
    tokenMessages: per(MESSAGES_PER_DAY, DAY),
    /**
     * And per proven binding and computer, as `hubSends` keeps for other
     * alerts but apart from it: a burst of 10 refilling one a minute, so one
     * computer cannot spend a phone's messages from all its others at once.
     * A computer's own backend admits 6 at once, then one a minute.
     */
    hubMessages: createBuckets({ capacity: 10, refillMs: MINUTE, now }),
    /**
     * Silent background wakes (#5689), apart from alerts and messages so they
     * never spend user-visible budgets: per token 3 an hour and 24 a day, and
     * per proven binding and computer 2 an hour (one every 30 minutes, matching
     * the computer's own 30-minute spacing).
     */
    tokenReconcilesHour: per(3, HOUR),
    tokenReconcilesDay: per(24, DAY),
    hubReconciles: per(2, HOUR),
  };
}
