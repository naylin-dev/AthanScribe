import { describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import ModalDialog from "./ModalDialog";

function DialogChildren() {
  return (
    <>
      <button type="button">First action</button>
      <button type="button">Last action</button>
    </>
  );
}

describe("ModalDialog smoke", () => {
  it("renders dialog semantics, moves focus inside, and restores focus on unmount", () => {
    const trigger = document.createElement("button");
    trigger.type = "button";
    trigger.textContent = "Open dialog";
    document.body.append(trigger);
    trigger.focus();
    const onEscape = vi.fn();

    const { unmount } = render(
      <ModalDialog className="modal" onEscape={onEscape} label="Test dialog">
        <DialogChildren />
      </ModalDialog>,
    );

    const dialog = screen.getByRole("dialog", { name: "Test dialog" });
    expect(dialog.getAttribute("aria-modal")).toBe("true");
    const first = screen.getByRole("button", { name: "First action" });
    expect(document.activeElement).toBe(first);

    unmount();
    expect(document.activeElement).toBe(trigger);
    expect(onEscape).not.toHaveBeenCalled();
    trigger.remove();
  });

  it("traps Tab and Shift+Tab inside the dialog", async () => {
    const user = userEvent.setup();
    render(
      <ModalDialog className="modal" onEscape={vi.fn()} label="Trapping dialog">
        <DialogChildren />
      </ModalDialog>,
    );

    const first = screen.getByRole("button", { name: "First action" });
    const last = screen.getByRole("button", { name: "Last action" });

    expect(document.activeElement).toBe(first);
    await user.tab({ shift: true });
    expect(document.activeElement).toBe(last);
    await user.tab();
    expect(document.activeElement).toBe(first);
  });

  it("calls onEscape only when escape handling is enabled", async () => {
    const user = userEvent.setup();
    const onEscape = vi.fn();
    const { rerender } = render(
      <ModalDialog className="modal" onEscape={onEscape} label="Escape dialog" escapeEnabled>
        <DialogChildren />
      </ModalDialog>,
    );

    await user.keyboard("{Escape}");
    expect(onEscape).toHaveBeenCalledTimes(1);

    rerender(
      <ModalDialog
        className="modal"
        onEscape={onEscape}
        label="Escape dialog"
        escapeEnabled={false}
      >
        <DialogChildren />
      </ModalDialog>,
    );
    await user.keyboard("{Escape}");
    expect(onEscape).toHaveBeenCalledTimes(1);

    rerender(
      <ModalDialog className="modal" onEscape={onEscape} label="Escape dialog" escapeEnabled>
        <DialogChildren />
      </ModalDialog>,
    );
    await user.keyboard("{Escape}");
    expect(onEscape).toHaveBeenCalledTimes(2);
  });

  it("skips hidden focusable elements when choosing initial focus", () => {
    render(
      <ModalDialog className="modal" onEscape={vi.fn()} label="Hidden focus dialog">
        <button type="button" hidden>
          Hidden action
        </button>
        <button type="button">Visible action</button>
      </ModalDialog>,
    );

    const visible = screen.getByRole("button", { name: "Visible action" });
    expect(document.activeElement).toBe(visible);
  });
});
