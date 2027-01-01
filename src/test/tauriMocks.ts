import { vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { platform } from "@tauri-apps/plugin-os";
import { relaunch } from "@tauri-apps/plugin-process";
import { check } from "@tauri-apps/plugin-updater";
import { getCurrentWebview } from "@tauri-apps/api/webview";

export type TauriCommandArgs = Record<string, unknown> | undefined;
export type TauriCommandHandler<TResult = unknown> = (
  args: TauriCommandArgs,
) => TResult | Promise<TResult>;

export interface TauriEvent<T> {
  event: string;
  id: number;
  payload: T;
}

export type TauriEventHandler<T> = (event: TauriEvent<T>) => void;

interface EventSubscription {
  eventName: string;
  handler: TauriEventHandler<unknown>;
  active: boolean;
}

const commandHandlers = new Map<string, TauriCommandHandler>();
let eventSubscriptions = new Set<EventSubscription>();
let nextEventId = 1;

export const invokeMock = vi.mocked(invoke);
export const listenMock = vi.mocked(listen);
export const openDialogMock = vi.mocked(open);
export const saveDialogMock = vi.mocked(save);
export const openUrlMock = vi.mocked(openUrl);
export const platformMock = vi.mocked(platform);
export const relaunchMock = vi.mocked(relaunch);
export const checkForUpdatesMock = vi.mocked(check);
export const getCurrentWebviewMock = vi.mocked(getCurrentWebview);

function installInvokeImplementation(): void {
  invokeMock.mockReset();
  invokeMock.mockImplementation(((command: string, args?: TauriCommandArgs) => {
    const handler = commandHandlers.get(command);
    if (!handler) {
      return Promise.reject(new Error(`Unhandled Tauri command: ${command}`));
    }
    try {
      return Promise.resolve(handler(args));
    } catch (error) {
      return Promise.reject(error);
    }
  }) as unknown as typeof invoke);
}

function installListenImplementation(): void {
  eventSubscriptions = new Set<EventSubscription>();
  nextEventId = 1;
  listenMock.mockReset();
  listenMock.mockImplementation(((eventName: string, handler: TauriEventHandler<unknown>) => {
    const subscription: EventSubscription = { eventName, handler, active: true };
    eventSubscriptions.add(subscription);
    const unlisten: UnlistenFn = vi.fn(async () => {
      if (!subscription.active) return;
      subscription.active = false;
      eventSubscriptions.delete(subscription);
    });
    return Promise.resolve(unlisten);
  }) as unknown as typeof listen);
}

function createUnlisten(): UnlistenFn {
  return async () => {};
}

function createWebviewStub(): ReturnType<typeof getCurrentWebview> {
  return {
    onDragDropEvent: vi.fn(async () => createUnlisten()),
  } as unknown as ReturnType<typeof getCurrentWebview>;
}

/**
 * Emit a typed Tauri event payload to the currently active listeners for that
 * event name. Emissions before subscription are not replayed.
 */
export function emitTauriEvent<T>(eventName: string, payload: T): void {
  const event: TauriEvent<T> = { event: eventName, id: nextEventId++, payload };
  for (const subscription of [...eventSubscriptions]) {
    if (subscription.active && subscription.eventName === eventName) {
      subscription.handler(event as TauriEvent<unknown>);
    }
  }
}

/** Number of currently active event listeners, optionally filtered by event name. */
export function getActiveEventListenerCount(eventName?: string): number {
  let count = 0;
  for (const subscription of eventSubscriptions) {
    if (subscription.active && (eventName === undefined || subscription.eventName === eventName)) {
      count += 1;
    }
  }
  return count;
}

/**
 * Register a typed fixture or handler for one Tauri command.
 * Handlers receive the command arguments object (or undefined).
 */
export function mockTauriCommand<TResult>(
  command: string,
  result: TResult | TauriCommandHandler<TResult>,
): void {
  commandHandlers.set(
    command,
    typeof result === "function"
      ? (args) => (result as TauriCommandHandler<TResult>)(args)
      : () => result,
  );
}

/** Register a command that rejects with the given error. */
export function mockTauriCommandError(command: string, error: unknown): void {
  commandHandlers.set(command, () => {
    throw error;
  });
}

/** Clear all command fixtures while keeping the explicit-unhandled-command behavior. */
export function clearTauriCommands(): void {
  commandHandlers.clear();
  invokeMock.mockClear();
}

/**
 * Reset all Tauri boundary mocks, event listeners, and default implementations.
 * Invoked automatically before and after each UI test.
 */
export function resetTauriMocks(): void {
  commandHandlers.clear();
  installInvokeImplementation();
  installListenImplementation();

  openDialogMock.mockReset();
  openDialogMock.mockResolvedValue(null);
  saveDialogMock.mockReset();
  saveDialogMock.mockResolvedValue(null);

  openUrlMock.mockReset();
  openUrlMock.mockResolvedValue(undefined);

  platformMock.mockReset();
  platformMock.mockResolvedValue("macos");

  relaunchMock.mockReset();
  relaunchMock.mockResolvedValue(undefined);

  checkForUpdatesMock.mockReset();
  checkForUpdatesMock.mockResolvedValue(null);

  getCurrentWebviewMock.mockReset();
  getCurrentWebviewMock.mockImplementation(createWebviewStub);
}
