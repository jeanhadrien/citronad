import type { Request, Response, NextFunction } from 'express';

// Fixed-window counters by key; expired windows are pruned periodically so
// memory stays bounded.
export class FixedWindow {
  private readonly limit: number;
  private readonly windowMs: number;
  private readonly hits = new Map<string, { windowStart: number; count: number }>();

  constructor(limit: number, windowMs: number) {
    this.limit = limit;
    this.windowMs = windowMs;
    setInterval(() => {
      const now = Date.now();
      for (const [key, h] of this.hits) if (now - h.windowStart >= windowMs) this.hits.delete(key);
    }, windowMs).unref();
  }

  /** Counts a hit: 0 when allowed, else the milliseconds until the window resets. */
  hit(key: string): number {
    const now = Date.now();
    let h = this.hits.get(key);
    if (!h || now - h.windowStart >= this.windowMs) {
      h = { windowStart: now, count: 0 };
      this.hits.set(key, h);
    }
    h.count++;
    return h.count > this.limit ? h.windowStart + this.windowMs - now : 0;
  }
}

// Per-IP limiter.
export function rateLimit(limit: number, windowMs: number) {
  const window = new FixedWindow(limit, windowMs);

  return (req: Request, res: Response, next: NextFunction): void => {
    const waitMs = window.hit(req.ip ?? 'unknown');
    if (waitMs > 0) {
      res.set('Retry-After', String(Math.ceil(waitMs / 1000)));
      res.status(429).json({ error: 'Too many requests' });
      return;
    }
    next();
  };
}
