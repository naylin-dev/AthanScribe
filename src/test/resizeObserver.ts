import type { TestRectInput } from "./layoutMocks";

export interface ResizeNotificationOptions {
  contentRect?: Partial<TestRectInput>;
}

interface ObserverRecord {
  observer: ResizeObserver;
  callback: ResizeObserverCallback;
  targets: Set<Element>;
}

const DEFAULT_RECT: TestRectInput = { x: 0, y: 0, width: 100, height: 20 };
let observers = new Set<ObserverRecord>();
let installed = false;
let previousDescriptor: PropertyDescriptor | undefined;

function createRect(input: TestRectInput): DOMRect {
  const x = input.x;
  const y = input.y;
  const width = input.width;
  const height = input.height;
  const rect = {
    x,
    y,
    width,
    height,
    top: y,
    left: x,
    right: x + width,
    bottom: y + height,
    toJSON: () => ({ x, y, width, height, top: y, left: x, right: x + width, bottom: y + height }),
  };
  return rect as unknown as DOMRect;
}

function createEntry(target: Element, options: ResizeNotificationOptions): ResizeObserverEntry {
  const contentRect = createRect({ ...DEFAULT_RECT, ...options.contentRect });
  return {
    target,
    contentRect,
    borderBoxSize: [],
    contentBoxSize: [],
    devicePixelContentBoxSize: [],
  } as unknown as ResizeObserverEntry;
}

class MockResizeObserver implements ResizeObserver {
  private readonly record: ObserverRecord;

  constructor(callback: ResizeObserverCallback) {
    this.record = { callback, observer: this, targets: new Set<Element>() };
    observers.add(this.record);
  }

  observe(target: Element): void {
    this.record.targets.add(target);
  }

  unobserve(target: Element): void {
    this.record.targets.delete(target);
  }

  disconnect(): void {
    this.record.targets.clear();
  }
}

/** Install a controllable ResizeObserver global for jsdom tests. */
export function installResizeObserverMock(): void {
  if (installed) return;
  installed = true;
  previousDescriptor = Object.getOwnPropertyDescriptor(globalThis, "ResizeObserver");
  Object.defineProperty(globalThis, "ResizeObserver", {
    configurable: true,
    writable: true,
    value: MockResizeObserver,
  });
}

/** Restore the original global ResizeObserver after a UI test file finishes. */
export function restoreResizeObserverMock(): void {
  if (!installed) return;
  installed = false;
  if (previousDescriptor) {
    Object.defineProperty(globalThis, "ResizeObserver", previousDescriptor);
  } else {
    delete (globalThis as unknown as Record<string, unknown>).ResizeObserver;
  }
  resetResizeObserverMock();
}

/** Remove all observers and observed targets; called automatically around UI tests. */
export function resetResizeObserverMock(): void {
  observers = new Set<ObserverRecord>();
}

export function getActiveResizeObservers(): ResizeObserver[] {
  return [...observers].map((record) => record.observer);
}

export function getObservedResizeTargets(observer: ResizeObserver): Element[] {
  const record = [...observers].find((entry) => entry.observer === observer);
  return record ? [...record.targets] : [];
}

/**
 * Notify active observers currently observing `target` with a resize entry.
 * Returns the number of observers notified.
 */
export function notifyResizeObserver(
  target: Element,
  options: ResizeNotificationOptions = {},
): number {
  let notified = 0;
  for (const record of [...observers]) {
    if (!record.targets.has(target)) continue;
    record.callback([createEntry(target, options)], record.observer);
    notified += 1;
  }
  return notified;
}
