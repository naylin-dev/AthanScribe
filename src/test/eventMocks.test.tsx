import { describe, expect, it, vi } from "vitest";
import { render, waitFor } from "@testing-library/react";
import { useEffect } from "react";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import {
  emitTauriEvent,
  getActiveEventListenerCount,
  resetTauriMocks,
} from "./tauriMocks";

describe("Tauri event mock contract", () => {
  it("delivers typed payloads to current subscribers only and supports multiple handlers", async () => {
    const first: number[] = [];
    const second: number[] = [];
    const other: number[] = [];

    const unlistenFirst = await listen<{ step: number }>("job-progress", (event) => {
      first.push(event.payload.step);
    });
    const unlistenSecond = await listen<{ step: number }>("job-progress", (event) => {
      second.push(event.payload.step);
    });
    const unlistenOther = await listen<{ step: number }>("model-progress", (event) => {
      other.push(event.payload.step);
    });

    emitTauriEvent("job-progress", { step: 1 });
    emitTauriEvent("model-progress", { step: 2 });

    expect(first).toEqual([1]);
    expect(second).toEqual([1]);
    expect(other).toEqual([2]);
    expect(getActiveEventListenerCount("job-progress")).toBe(2);
    expect(getActiveEventListenerCount("model-progress")).toBe(1);

    await unlistenFirst();
    await unlistenSecond();
    await unlistenOther();
  });

  it("makes unlisten observable, safe to call repeatedly, and stop later delivery", async () => {
    const received: number[] = [];
    const unlisten = await listen<{ step: number }>("job-progress", (event) => {
      received.push(event.payload.step);
    });

    emitTauriEvent("job-progress", { step: 1 });
    expect(unlisten).toHaveBeenCalledTimes(0);
    await unlisten();
    expect(unlisten).toHaveBeenCalledTimes(1);
    await unlisten();
    expect(unlisten).toHaveBeenCalledTimes(2);
    emitTauriEvent("job-progress", { step: 2 });

    expect(received).toEqual([1]);
    expect(getActiveEventListenerCount("job-progress")).toBe(0);
  });

  it("does not deliver pre-subscription events and resets listeners between tests", async () => {
    const received: number[] = [];
    emitTauriEvent("late-event", { step: 1 });

    const unlisten = await listen<{ step: number }>("late-event", (event) => {
      received.push(event.payload.step);
    });
    emitTauriEvent("late-event", { step: 2 });
    expect(received).toEqual([2]);

    resetTauriMocks();
    expect(getActiveEventListenerCount("late-event")).toBe(0);
    emitTauriEvent("late-event", { step: 3 });
    expect(received).toEqual([2]);

    const nextUnlisten = await listen<{ step: number }>("late-event", (event) => {
      received.push(event.payload.step);
    });
    emitTauriEvent("late-event", { step: 4 });
    expect(received).toEqual([2, 4]);

    await unlisten();
    await nextUnlisten();
  });

  it("unsubscribes a component listener on unmount", async () => {
    const onEvent = vi.fn<(step: number) => void>();
    function EventSubscriber() {
      useEffect(() => {
        let disposed = false;
        let unlisten: UnlistenFn | undefined;
        void listen<{ step: number }>("close-requested", (event) => {
          onEvent(event.payload.step);
        }).then((stop) => {
          if (disposed) void stop();
          else unlisten = stop;
        });
        return () => {
          disposed = true;
          if (unlisten) void unlisten();
        };
      }, []);
      return null;
    }

    const { unmount } = render(<EventSubscriber />);
    await waitFor(() => expect(getActiveEventListenerCount("close-requested")).toBe(1));
    emitTauriEvent("close-requested", { step: 1 });
    expect(onEvent).toHaveBeenCalledWith(1);

    unmount();
    await waitFor(() => expect(getActiveEventListenerCount("close-requested")).toBe(0));
    emitTauriEvent("close-requested", { step: 2 });
    expect(onEvent).toHaveBeenCalledTimes(1);
  });

  let failedEventCalls = 0;

  it.fails("leaves a subscription behind when a test throws", async () => {
    await listen<{ step: number }>("failing-event", (event) => {
      failedEventCalls += event.payload.step;
    });
    emitTauriEvent("failing-event", { step: 1 });
    expect(failedEventCalls).toBe(1);
    throw new Error("expected test failure");
  });

  it("cleans up event listeners after a failing test", () => {
    expect(getActiveEventListenerCount("failing-event")).toBe(0);
    emitTauriEvent("failing-event", { step: 2 });
    expect(failedEventCalls).toBe(1);
  });
});
