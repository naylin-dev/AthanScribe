# Frontend testing

AthanScribe has two frontend test runners: the existing Node test runner for pure helpers, configuration, and source-level checks, and Vitest + React Testing Library + jsdom for interactive React component tests.

## Commands

- `npm test` — runs the Node suite and the UI suite sequentially through the cross-platform orchestrator. Both suites always execute even if the first one fails, and the command exits non-zero if either suite fails.
- `npm run test:node` — runs only the Node tests under `tests/` through the Node test runner (`node --test` on discovered `*.test.mjs`, `*.test.js`, and `*.test.cjs` files).
- `npm run test:typecheck` — type-checks test setup, test files, and the Vitest configuration with strict TypeScript settings.
- `npm run test:ui` — runs the test type-check and then the non-watch Vitest suite.
- `npm run build` — unchanged production TypeScript check and Vite build.

## Test locations and conventions

- Component/DOM tests live beside the frontend source they test and use the `*.test.ts` or `*.test.tsx` naming convention under `src/**`. Vitest discovers these files and excludes `tests/**`.
- Node tests stay under `tests/` and are not executed by Vitest.
- Tests use explicit imports from `vitest` and stay under strict TypeScript. Do not rely on implicit globals or `any` casts.
- Component tests render real components with public props and query accessible roles, labels, and text. Assert observable DOM behavior, focus, ARIA state, and state transitions rather than CSS classes, implementation details, or geometry.
- Use `@testing-library/user-event` for realistic keyboard/pointer interaction; use `fireEvent` only for lower-level event dispatch.

## Public test-helper interfaces

The shared setup runs automatically before each UI test file. It installs the jsdom layout mocks, mocks the Tauri IPC/plugin boundary, resets mocks and overrides before and after each test, cleans up Testing Library renders, clears the test body, and restores real timers.

### Tauri boundary mocks (`src/test/tauriMocks.ts`)

Mock at the external Tauri boundary, not at internal `api.ts` helpers.

- `mockTauriCommand(command, resultOrHandler)` — register a typed fixture value or handler for one mocked `invoke` command. Handlers receive the command arguments object or `undefined`.
- `mockTauriCommandError(command, error)` — register a rejecting command.
- `clearTauriCommands()` — clear command fixtures while preserving the explicit unhandled-command failure behavior.
- `resetTauriMocks()` — reset all command and plugin mocks to defaults; called automatically before and after each test.
- `invokeMock` — the mocked `invoke` function for call assertions (`toHaveBeenCalledWith`, `mock.calls`, etc.). Unconfigured commands reject with `Unhandled Tauri command: <name>` so missing backend setup is visible.
- Plugin doubles exported for the APIs imported by the frontend graph: `listenMock`, `openDialogMock`, `saveDialogMock`, `openUrlMock`, `platformMock`, `relaunchMock`, `checkForUpdatesMock`, `getCurrentWebviewMock`. Each has deterministic defaults and can be configured per test; no native dialogs, processes, network, or real WebView are used.

The actual mocked modules are `@tauri-apps/api/core`, `@tauri-apps/api/event`, `@tauri-apps/api/webview`, and the process, dialog, opener, os, and updater plugins. Extend this list only when the frontend import graph actually needs another API.

### Tauri event mocks (`src/test/tauriMocks.ts`)

Event listening is mocked in-memory so components can be exercised without a Tauri runtime:

- `listen(eventName, handler)` (through `listenMock`) returns a Promise resolving to a `vi.fn` unlisten function. Calling `unlisten` marks the subscription inactive, removes it, and stops later delivery. The call count stays observable, and repeated calls are safe/idempotent.
- Only currently active subscribers for the matching event name receive emissions. Multiple handlers per event are independent, other event names are isolated, and events emitted before a subscription are not replayed.
- `emitTauriEvent<T>(eventName, payload)` delivers `{ event, id, payload }` to active listeners for that event name. The payload type is inferred from the argument.
- `getActiveEventListenerCount(eventName?)` reports the number of active listeners, optionally scoped to one event name.
- Components that subscribe via `listen` must still call their unlisten function in their effect cleanup; tests can assert `getActiveEventListenerCount(...)` returns to 0 after unmount.
- Event subscriptions are cleared and reinstalled by `resetTauriMocks()` before and after every test, so listeners never leak between tests even when a test fails.

### Fake timers (`src/test/timers.ts`)

Use these helpers instead of calling `vi.useFakeTimers()` directly so timer state is cleaned up deterministically:

- `enableFakeTimers({ now? })` — enable Vitest fake timers, optionally at a fixed clock.
- `advanceTimersByTime(ms)`, `advanceTimersByTimeAsync(ms)`, `runAllTimers()`, `runAllTimersAsync()`, `setSystemTime(time)` — deterministic timer and clock control.
- `pendingTimerCount()` — number of pending fake timers; returns `0` while real timers are active.
- `restoreTestTimers()` — clears pending fake timers and restores real timers. Called automatically in `afterEach`, so fake timers never leak even when a test throws after scheduling work.
- `lastRestoredTimerCount()` — number of pending fake timers cleared by the most recent `restoreTestTimers()` call, useful for asserting failure-path cleanup.

### ResizeObserver mock (`src/test/resizeObserver.ts`)

jsdom has no `ResizeObserver`, so the setup installs a controllable global double:

- `new ResizeObserver(callback)` registers a mock observer supporting `observe`, `unobserve`, and `disconnect` for multiple observers and targets.
- `notifyResizeObserver(target, { contentRect? })` calls each observer watching `target` with a single entry containing `target` and a full `contentRect` (defaults to `{ x: 0, y: 0, width: 100, height: 20 }`, overridable per call) plus empty box-size arrays. Returns the number of observers notified.
- `getActiveResizeObservers()` and `getObservedResizeTargets(observer)` inspect current mock state.
- `resetResizeObserverMock()` clears observers and targets; called automatically before and after each test. `installResizeObserverMock()` / `restoreResizeObserverMock()` run in `beforeAll` / `afterAll`.

### Failure cleanup

Each seam resets in `afterEach` even when a test fails or throws, and the contract tests verify this with `it.fails` tests followed by cleanup assertions. If you add a new global seam, wire its reset into `src/test/setup.ts` in both `beforeEach` and `afterEach`, and add a failing-then-cleanup contract test.

### TranscriptEditor smoke (`src/components/TranscriptEditor.test.tsx`)

The editor smoke test renders `TranscriptEditor` with supplied transcript data and mocks only the Tauri `invoke` boundary (`update_segment_text`). It verifies the rendered segment and accessible controls, that saving an edit invokes `update_segment_text` with `{ segmentId, editedText }`, and that the successful save shows the updated text and saved status. Unsaved-edit protection, revision conflict handling, and the U1 save coordinator are intentionally out of scope.

### Layout and visibility mocks (`src/test/layoutMocks.ts`)

jsdom has no layout engine, so the setup installs deterministic `getClientRects`, `getBoundingClientRect`, and `checkVisibility` behavior with predictable defaults:

- Elements are visible by default unless they are hidden or inside a `hidden` or `aria-hidden="true"` ancestor, or have inline `display: none` / `visibility: hidden`.
- Per-element overrides let a test control visibility or rect responses without a global "everything is visible" switch:
  - `isElementVisible(element)`
  - `setElementVisibility(element, visible)`
  - `setElementRect(element, { x?, y?, width?, height? })`
  - `setElementLayout(element, { visible?, rect? })`
  - `clearElementLayout(element)`
  - `resetLayoutMocks()` — clears test overrides; called automatically before and after each test.
- Hidden elements remain testable as hidden. Do not rely on geometry for assertions; use overrides only to drive visibility/focus behavior.

### Usage example

```tsx
import { listen } from "@tauri-apps/api/event";

import {
  emitTauriEvent,
  getActiveEventListenerCount,
  mockTauriCommand,
} from "../test/tauriMocks";
import { advanceTimersByTime, enableFakeTimers, pendingTimerCount } from "../test/timers";
import { notifyResizeObserver } from "../test/resizeObserver";

it("reacts to a backend event and a scheduled timeout", async () => {
  mockTauriCommand("job_status", { status: "running" });
  enableFakeTimers();

  const unlisten = await listen<{ jobId: string }>("job-updated", (event) => {
    // update observable UI state, then assert on it
  });
  emitTauriEvent("job-updated", { jobId: "job-1" });
  expect(getActiveEventListenerCount("job-updated")).toBe(1);

  window.setTimeout(() => {}, 250);
  expect(pendingTimerCount()).toBe(1);
  advanceTimersByTime(250);

  await unlisten(); // repeated calls are safe
  await unlisten();
  expect(getActiveEventListenerCount("job-updated")).toBe(0);
});
```

ResizeObserver-driven layouts follow the same shape:

```tsx
const target = document.createElement("div");
document.body.append(target);
const observer = new ResizeObserver(callback);
observer.observe(target);
notifyResizeObserver(target, { contentRect: { width: 640, height: 320 } });
// assert the component's visible behavior, then clean up if testing lifecycle
observer.disconnect();
```

Use `getActiveResizeObservers()` / `getObservedResizeTargets()` when the observer lifecycle itself matters.

Layout overrides drive visibility-dependent behavior without a real layout engine:

```tsx
import { isElementVisible, setElementRect, setElementVisibility } from "../test/layoutMocks";

const hiddenTrigger = screen.getByRole("button", { name: "Hidden action" });
hiddenTrigger.hidden = true;
expect(isElementVisible(hiddenTrigger)).toBe(false);

setElementVisibility(hiddenTrigger, true);
setElementRect(hiddenTrigger, { width: 120, height: 32 });
expect(hiddenTrigger.getBoundingClientRect().width).toBe(120);
// Overrides reset automatically after each test.
```

### Setup lifecycle (`src/test/setup.ts`)

`beforeAll` installs layout mocks and the ResizeObserver double once per test file. `beforeEach` resets Tauri command/event/plugin mocks, layout overrides, and ResizeObserver state. `afterEach` runs Testing Library cleanup, clears the document body, restores real timers, and resets mocks/overrides even when a test fails. `afterAll` restores the original jsdom prototype methods and ResizeObserver global.

## Scope boundaries

T1 covers only the DOM test foundation and existing-behavior smoke tests (ModalDialog and TranscriptEditor in this slice). Do not fix component defects or add unsaved-edit/save-coordinator/export/virtualization behavior as part of the test-stack work; later PRs add their own behavior tests on these seams.
