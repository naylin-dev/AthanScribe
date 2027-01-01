import { describe, expect, it, vi } from "vitest";

import {
  advanceTimersByTime,
  advanceTimersByTimeAsync,
  enableFakeTimers,
  lastRestoredTimerCount,
  pendingTimerCount,
  restoreTestTimers,
  runAllTimers,
  runAllTimersAsync,
  setSystemTime,
} from "./timers";

describe("timer mock helpers", () => {
  it("controls time and intervals deterministically", async () => {
    const callback = vi.fn();
    enableFakeTimers({ now: 1000 });
    expect(vi.isFakeTimers()).toBe(true);
    expect(Date.now()).toBe(1000);

    setSystemTime(2500);
    expect(Date.now()).toBe(2500);

    const interval = window.setInterval(callback, 100);
    expect(pendingTimerCount()).toBe(1);

    advanceTimersByTime(250);
    expect(callback).toHaveBeenCalledTimes(2);

    await advanceTimersByTimeAsync(100);
    expect(callback).toHaveBeenCalledTimes(3);

    window.clearInterval(interval);
    expect(pendingTimerCount()).toBe(0);
  });

  it("runs scheduled timers to completion", async () => {
    enableFakeTimers();
    const immediate = vi.fn();
    const delayed = vi.fn();
    window.setTimeout(immediate, 1000);
    runAllTimers();
    expect(immediate).toHaveBeenCalledTimes(1);

    window.setTimeout(delayed, 5000);
    await runAllTimersAsync();
    expect(delayed).toHaveBeenCalledTimes(1);
    expect(pendingTimerCount()).toBe(0);
  });

  it("restores real timers and clears pending work explicitly", () => {
    enableFakeTimers();
    window.setTimeout(() => {}, 100);
    expect(pendingTimerCount()).toBe(1);

    restoreTestTimers();
    expect(vi.isFakeTimers()).toBe(false);
    expect(pendingTimerCount()).toBe(0);
    expect(lastRestoredTimerCount()).toBe(1);
  });

  it.fails("leaves a scheduled timer when a test throws", () => {
    enableFakeTimers({ now: 5000 });
    window.setInterval(() => {}, 50);
    expect(pendingTimerCount()).toBe(1);
    throw new Error("expected test failure");
  });

  it("restores real timers and clears scheduled work after a failing test", () => {
    expect(vi.isFakeTimers()).toBe(false);
    expect(pendingTimerCount()).toBe(0);
    expect(lastRestoredTimerCount()).toBe(1);
  });
});
