import { afterAll, afterEach, beforeAll, beforeEach, vi } from "vitest";
import { cleanup } from "@testing-library/react";

import {
  installLayoutMocks,
  resetLayoutMocks,
  restoreLayoutMocks,
} from "./layoutMocks";
import {
  installResizeObserverMock,
  resetResizeObserverMock,
  restoreResizeObserverMock,
} from "./resizeObserver";
import { resetTauriMocks } from "./tauriMocks";
import { restoreTestTimers } from "./timers";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn(), save: vi.fn() }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));
vi.mock("@tauri-apps/plugin-os", () => ({ platform: vi.fn() }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn() }));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn() }));

beforeAll(() => {
  installLayoutMocks();
  installResizeObserverMock();
});

beforeEach(() => {
  resetTauriMocks();
  resetLayoutMocks();
  resetResizeObserverMock();
});

afterEach(() => {
  cleanup();
  document.body.replaceChildren();
  restoreTestTimers();
  vi.restoreAllMocks();
  resetTauriMocks();
  resetLayoutMocks();
  resetResizeObserverMock();
});

afterAll(() => {
  restoreLayoutMocks();
  restoreResizeObserverMock();
});
