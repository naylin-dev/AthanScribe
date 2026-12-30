import { useEffect, useRef, type ReactNode } from "react";

const FOCUSABLE_SELECTOR =
  'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

interface Props {
  className: string;
  onEscape: () => void;
  escapeEnabled?: boolean;
  label?: string;
  labelledBy?: string;
  children: ReactNode;
}

interface ModalInstance {
  card: HTMLDivElement;
  onEscape: () => void;
  escapeEnabled: () => boolean;
  focusInside: (backward?: boolean) => void;
}

const modalStack: ModalInstance[] = [];

function visibleFocusables(card: HTMLElement): HTMLElement[] {
  return Array.from(card.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter(
    (el) => !el.closest("[hidden], [aria-hidden='true']") && el.getClientRects().length > 0,
  );
}

function handleDocumentKeyDown(event: KeyboardEvent) {
  const modal = modalStack[modalStack.length - 1];
  if (!modal) return;
  if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    if (modal.escapeEnabled()) modal.onEscape();
    return;
  }
  if (event.key !== "Tab") return;
  const items = visibleFocusables(modal.card);
  if (items.length === 0) {
    event.preventDefault();
    modal.card.focus();
    return;
  }
  const first = items[0];
  const last = items[items.length - 1];
  const active = document.activeElement;
  if (active === modal.card || !modal.card.contains(active)) {
    event.preventDefault();
    modal.focusInside(event.shiftKey);
  } else if (event.shiftKey && active === first) {
    event.preventDefault();
    last.focus();
  } else if (!event.shiftKey && active === last) {
    event.preventDefault();
    first.focus();
  }
}

function handleDocumentFocusIn(event: FocusEvent) {
  const modal = modalStack[modalStack.length - 1];
  if (!modal || !(event.target instanceof Node)) return;
  if (event.target instanceof Element && event.target.closest(".toast")) return;
  if (!modal.card.contains(event.target)) modal.focusInside();
}

export default function ModalDialog({
  className,
  onEscape,
  escapeEnabled = true,
  label,
  labelledBy,
  children,
}: Props) {
  const cardRef = useRef<HTMLDivElement>(null);
  const onEscapeRef = useRef(onEscape);
  const escapeEnabledRef = useRef(escapeEnabled);

  useEffect(() => {
    onEscapeRef.current = onEscape;
    escapeEnabledRef.current = escapeEnabled;
  });

  useEffect(() => {
    const previouslyFocused =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const card = cardRef.current;
    if (!card) return;

    const focusInside = (backward = false) => {
      const items = visibleFocusables(card);
      const target = items.length > 0 ? items[backward ? items.length - 1 : 0] : card;
      target.focus();
    };
    const instance: ModalInstance = {
      card,
      onEscape: () => onEscapeRef.current(),
      escapeEnabled: () => escapeEnabledRef.current,
      focusInside,
    };

    if (modalStack.length === 0) {
      document.addEventListener("keydown", handleDocumentKeyDown, true);
      document.addEventListener("focusin", handleDocumentFocusIn, true);
    }
    modalStack.push(instance);
    focusInside();

    return () => {
      const index = modalStack.indexOf(instance);
      if (index !== -1) modalStack.splice(index, 1);
      if (modalStack.length === 0) {
        document.removeEventListener("keydown", handleDocumentKeyDown, true);
        document.removeEventListener("focusin", handleDocumentFocusIn, true);
      }
      if (
        previouslyFocused &&
        document.contains(previouslyFocused) &&
        !previouslyFocused.hasAttribute("disabled") &&
        previouslyFocused.checkVisibility?.() !== false
      ) {
        previouslyFocused.focus();
      }
    };
  }, []);

  return (
    <div
      className="modal-scrim"
      role="dialog"
      aria-modal="true"
      aria-label={label}
      aria-labelledby={labelledBy}
    >
      <div className={`modal-card ${className}`} ref={cardRef} tabIndex={-1}>
        {children}
      </div>
    </div>
  );
}
