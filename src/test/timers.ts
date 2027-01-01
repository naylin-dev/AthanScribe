import { vi } from "vitest";

export interface FakeTimerOptions {
  now?: number;
}

let lastRestoredPendingTimerCount = 0;

/** Enable deterministic Vitest fake timers, optionally starting at a fixed clock. */
export function enableFakeTimers(options: FakeTimerOptions = {}): void {
  lastRestoredPendingTimerCount = 0;
  if (options.now === undefined) {
    vi.useFakeTimers();
  } else {
    vi.useFakeTimers({ now: options.now });
  }
}

export function advanceTimersByTime(ms: number): void {
  vi.advanceTimersByTime(ms);
}

export async function advanceTimersByTimeAsync(ms: number): Promise<void> {
  await vi.advanceTimersByTimeAsync(ms);
}

export function runAllTimers(): void {
  vi.runAllTimers();
}

export async function runAllTimersAsync(): Promise<void> {
  await vi.runAllTimersAsync();
}

export function setSystemTime(time: number | Date): void {
  vi.setSystemTime(time);
}

/**
 * Number of currently pending fake timers. Returns 0 while real timers are
 * active, including after `restoreTestTimers()`.
 */
export function pendingTimerCount(): number {
  return vi.isFakeTimers() ? vi.getTimerCount() : 0;
}

/**
 * Clear pending timers and restore real timers. Called automatically after
 * every UI test, including passing and failing tests.
 */
export function restoreTestTimers(): void {
  if (!vi.isFakeTimers()) return;
  lastRestoredPendingTimerCount = vi.getTimerCount();
  vi.clearAllTimers();
  vi.useRealTimers();
}

/** Pending fake timers cleared by the most recent `restoreTestTimers()` call. */
export function lastRestoredTimerCount(): number {
  return lastRestoredPendingTimerCount;
}
