import type { AccountDoc, BatchCursor, RankedKeyDoc, RatingDoc, ReplayDoc, Store, TrustedIdentityDoc, Tx } from './types';

/** Process-local store. Everything is lost on restart. */
export class MemoryStore implements Store {
  private accounts = new Map<string, AccountDoc>();
  private ratings = new Map<string, RatingDoc>();
  private keys = new Map<string, RankedKeyDoc>();
  private cursors = new Map<string, BatchCursor>();
  private replays = new Map<string, ReplayDoc>();
  /** Serializes transactions, like a single writer would. */
  private queue: Promise<unknown> = Promise.resolve();

  private identities = new Map<string, TrustedIdentityDoc>();

  constructor(rankedKeys: RankedKeyDoc[] = [], identities: TrustedIdentityDoc[] = []) {
    for (const key of rankedKeys) this.keys.set(key.id, key);
    for (const identity of identities) this.identities.set(identity.id, identity);
  }

  transaction<T>(fn: (tx: Tx) => Promise<T>): Promise<T> {
    const run = async (): Promise<T> => {
      const ratingWrites = new Map<string, RatingDoc>();
      const cursorWrites = new Map<string, BatchCursor>();
      const tx: Tx = {
        rating: async (id) => ratingWrites.get(id) ?? this.ratings.get(id),
        putRating: (doc) => void ratingWrites.set(doc.id, { ...doc }),
        cursor: async (id) => cursorWrites.get(id) ?? this.cursors.get(id),
        putCursor: (id, cursor) => void cursorWrites.set(id, { ...cursor }),
      };
      const result = await fn(tx);
      // Commit only after fn succeeded: a throw leaves no partial update.
      for (const [id, doc] of ratingWrites) this.ratings.set(id, doc);
      for (const [id, cursor] of cursorWrites) this.cursors.set(id, cursor);
      return result;
    };
    const next = this.queue.then(run, run);
    this.queue = next.catch(() => undefined);
    return next;
  }

  async createAccount(account: AccountDoc, rating: RatingDoc): Promise<void> {
    this.accounts.set(account.id, account);
    this.ratings.set(rating.id, rating);
  }

  async account(id: string) {
    return this.accounts.get(id);
  }

  async rating(id: string) {
    return this.ratings.get(id);
  }

  async setDisplayName(accountId: string, displayName: string) {
    const account = this.accounts.get(accountId);
    if (account) account.displayName = displayName;
    const rating = this.ratings.get(`acct:${accountId}`);
    if (rating) rating.displayName = displayName;
  }

  async rankedKey(id: string) {
    return this.keys.get(id);
  }

  async trustedIdentity(email: string) {
    return this.identities.get(email);
  }

  async leaderboard(limit: number) {
    return [...this.ratings.values()]
      .filter((r) => r.eligible)
      .sort((a, b) => b.rating - a.rating)
      .slice(0, limit);
  }

  async countEligibleAbove(rating: number) {
    let n = 0;
    for (const r of this.ratings.values()) if (r.eligible && r.rating > rating) n++;
    return n;
  }

  async putReplay(doc: ReplayDoc) {
    this.replays.set(doc.matchId, { ...doc });
  }

  async replay(matchId: string) {
    const doc = this.replays.get(matchId);
    return doc ? { ...doc } : undefined;
  }

  async deleteReplay(matchId: string) {
    this.replays.delete(matchId);
  }
}
