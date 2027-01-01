import { describe, expect, it } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { check } from "@tauri-apps/plugin-updater";

import {
  clearElementLayout,
  isElementVisible,
  resetLayoutMocks,
  setElementLayout,
  setElementRect,
  setElementVisibility,
} from "./layoutMocks";
import {
  checkForUpdatesMock,
  invokeMock,
  mockTauriCommand,
  mockTauriCommandError,
  openDialogMock,
  resetTauriMocks,
} from "./tauriMocks";

function elementCheckVisibility(element: Element): boolean {
  return (
    (element as Element & { checkVisibility?: () => boolean }).checkVisibility?.() ?? false
  );
}

describe("Tauri mock helpers", () => {
  it("returns typed fixtures and records command calls", async () => {
    mockTauriCommand("app_info", { name: "AthanScribe", version: "0.1.3" });

    const info = await invoke<{ name: string; version: string }>("app_info");

    expect(info).toEqual({ name: "AthanScribe", version: "0.1.3" });
    expect(invokeMock).toHaveBeenCalledTimes(1);
    expect(invokeMock.mock.calls[0]?.[0]).toBe("app_info");
  });

  it("passes command arguments to a handler and supports rejections", async () => {
    mockTauriCommand("echo", (args) => ({ received: args?.value }));
    mockTauriCommandError("failing_command", new Error("backend unavailable"));

    await expect(invoke("echo", { value: "hello" })).resolves.toEqual({ received: "hello" });
    await expect(invoke("failing_command")).rejects.toThrow("backend unavailable");
  });

  it("rejects unconfigured commands explicitly", async () => {
    await expect(invoke("missing_command")).rejects.toThrow(
      "Unhandled Tauri command: missing_command",
    );
  });

  it("resets invoke and plugin mocks to defaults between tests", async () => {
    mockTauriCommand("app_info", { name: "AthanScribe", version: "0.1.3" });
    openDialogMock.mockResolvedValue("/tmp/chosen.wav");
    checkForUpdatesMock.mockResolvedValue(null);

    await expect(invoke("app_info")).resolves.toEqual({ name: "AthanScribe", version: "0.1.3" });
    await expect(open({ multiple: false, directory: false })).resolves.toBe("/tmp/chosen.wav");

    resetTauriMocks();

    expect(invokeMock).not.toHaveBeenCalled();
    expect(openDialogMock).not.toHaveBeenCalled();
    await expect(invoke("app_info")).rejects.toThrow("Unhandled Tauri command: app_info");
    await expect(open({ multiple: false, directory: false })).resolves.toBeNull();
    await expect(check()).resolves.toBeNull();
  });
});

describe("layout mock helpers", () => {
  it("keeps hidden and aria-hidden elements hidden by default", () => {
    const visible = document.createElement("button");
    document.body.append(visible);

    const hidden = document.createElement("button");
    hidden.hidden = true;
    document.body.append(hidden);

    const ariaHiddenGroup = document.createElement("div");
    ariaHiddenGroup.setAttribute("aria-hidden", "true");
    const ariaHiddenChild = document.createElement("button");
    ariaHiddenGroup.append(ariaHiddenChild);
    document.body.append(ariaHiddenGroup);

    const styledHidden = document.createElement("button");
    styledHidden.style.display = "none";
    document.body.append(styledHidden);

    expect(isElementVisible(visible)).toBe(true);
    expect(visible.getClientRects().length).toBe(1);
    expect(elementCheckVisibility(visible)).toBe(true);

    expect(isElementVisible(hidden)).toBe(false);
    expect(hidden.getClientRects().length).toBe(0);
    expect(elementCheckVisibility(hidden)).toBe(false);

    expect(isElementVisible(ariaHiddenChild)).toBe(false);
    expect(ariaHiddenChild.getClientRects().length).toBe(0);
    expect(isElementVisible(styledHidden)).toBe(false);
  });

  it("supports per-element visibility and rect overrides and resets them", () => {
    const element = document.createElement("div");
    document.body.append(element);

    setElementVisibility(element, false);
    expect(isElementVisible(element)).toBe(false);
    expect(element.getClientRects().length).toBe(0);

    setElementLayout(element, { visible: true });
    setElementRect(element, { x: 3, y: 4, width: 42, height: 7 });
    expect(isElementVisible(element)).toBe(true);
    const rect = element.getBoundingClientRect();
    expect(rect.left).toBe(3);
    expect(rect.top).toBe(4);
    expect(rect.width).toBe(42);
    expect(rect.height).toBe(7);
    expect(element.getClientRects().item(0)?.width).toBe(42);

    clearElementLayout(element);
    expect(element.getClientRects().item(0)?.width).toBe(100);

    setElementVisibility(element, false);
    resetLayoutMocks();
    expect(isElementVisible(element)).toBe(true);
  });

  const failedLayoutElement = document.createElement("div");

  it.fails("leaves a layout override active when a test throws", () => {
    setElementVisibility(failedLayoutElement, false);
    expect(isElementVisible(failedLayoutElement)).toBe(false);
    throw new Error("expected test failure");
  });

  it("clears layout overrides after a failing test", () => {
    expect(isElementVisible(failedLayoutElement)).toBe(true);
  });
});
