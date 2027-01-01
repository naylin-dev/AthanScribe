import { describe, expect, it, vi } from "vitest";

import {
  getActiveResizeObservers,
  getObservedResizeTargets,
  notifyResizeObserver,
} from "./resizeObserver";

describe("ResizeObserver mock contract", () => {
  it("supports multiple observers and targets with controlled entries", () => {
    const targetA = document.createElement("div");
    const targetB = document.createElement("div");
    document.body.append(targetA, targetB);

    const callbackA = vi.fn<ResizeObserverCallback>();
    const callbackB = vi.fn<ResizeObserverCallback>();
    const observerA = new ResizeObserver(callbackA);
    const observerB = new ResizeObserver(callbackB);

    observerA.observe(targetA);
    observerA.observe(targetB);
    observerB.observe(targetA);

    expect(getActiveResizeObservers()).toEqual([observerA, observerB]);
    expect(getObservedResizeTargets(observerA)).toEqual([targetA, targetB]);

    const notified = notifyResizeObserver(targetA, {
      contentRect: { x: 5, y: 6, width: 320, height: 180 },
    });
    expect(notified).toBe(2);
    expect(callbackA).toHaveBeenCalledTimes(1);
    expect(callbackB).toHaveBeenCalledTimes(1);

    const callsA = vi.mocked(callbackA).mock.calls;
    const entry = callsA[0]?.[0]?.[0];
    expect(entry?.target).toBe(targetA);
    expect(entry?.contentRect.width).toBe(320);
    expect(entry?.contentRect.height).toBe(180);
    expect(entry?.contentRect.left).toBe(5);
    expect(callsA[0]?.[1]).toBe(observerA);

    observerA.unobserve(targetA);
    expect(getObservedResizeTargets(observerA)).toEqual([targetB]);
    expect(notifyResizeObserver(targetA)).toBe(1);
    expect(callbackA).toHaveBeenCalledTimes(1);
    expect(callbackB).toHaveBeenCalledTimes(2);

    observerB.disconnect();
    expect(getObservedResizeTargets(observerB)).toEqual([]);
    expect(notifyResizeObserver(targetB)).toBe(1);
    expect(callbackA).toHaveBeenCalledTimes(2);
  });

  it("does not notify disconnected observers or unobserved targets", () => {
    const target = document.createElement("div");
    document.body.append(target);
    const callback = vi.fn<ResizeObserverCallback>();
    const observer = new ResizeObserver(callback);

    expect(notifyResizeObserver(target)).toBe(0);
    observer.observe(target);
    observer.disconnect();

    expect(notifyResizeObserver(target)).toBe(0);
    expect(callback).not.toHaveBeenCalled();
  });

  it.fails("leaves an active observer when a test throws", () => {
    const observer = new ResizeObserver(() => {});
    observer.observe(document.body);
    expect(getActiveResizeObservers()).toHaveLength(1);
    throw new Error("expected test failure");
  });

  it("cleans up ResizeObserver state after a failing test", () => {
    expect(getActiveResizeObservers()).toHaveLength(0);
  });
});
