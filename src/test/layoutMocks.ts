export interface TestRectInput {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface ElementLayoutOptions {
  visible?: boolean;
  rect?: Partial<TestRectInput>;
}

interface MutableElementPrototype {
  getClientRects: () => DOMRectList;
  getBoundingClientRect: () => DOMRect;
  checkVisibility?: (options?: {
    checkOpacity?: boolean;
    checkVisibilityCSS?: boolean;
  }) => boolean;
}

const DEFAULT_RECT: TestRectInput = { x: 0, y: 0, width: 100, height: 20 };
let layoutOverrides = new WeakMap<Element, ElementLayoutOptions>();
let installed = false;
const originalDescriptors = new Map<PropertyKey, PropertyDescriptor | undefined>();

/** Build a deterministic DOMRect from explicit coordinates. */
export function createTestRect(input: TestRectInput): DOMRect {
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

function isHiddenByDom(element: Element): boolean {
  if (element.closest("[hidden], [aria-hidden='true']")) return true;
  for (let current: Element | null = element; current; current = current.parentElement) {
    if (
      current instanceof HTMLElement &&
      (current.style.display === "none" || current.style.visibility === "hidden")
    ) {
      return true;
    }
  }
  return false;
}

function rectFor(element: Element): TestRectInput {
  const override = layoutOverrides.get(element)?.rect;
  return { ...DEFAULT_RECT, ...override };
}

/** Whether an element is currently treated as visible by the jsdom layout mocks. */
export function isElementVisible(element: Element): boolean {
  const override = layoutOverrides.get(element);
  if (override?.visible !== undefined) return override.visible;
  return !isHiddenByDom(element);
}

/**
 * Override visibility/layout for one element in the current test.
 * Per-element overrides take precedence over the predictable DOM defaults.
 */
export function setElementLayout(element: Element, layout: ElementLayoutOptions): void {
  layoutOverrides.set(element, { ...layoutOverrides.get(element), ...layout });
}

export function setElementVisibility(element: Element, visible: boolean): void {
  setElementLayout(element, { visible });
}

export function setElementRect(element: Element, rect: Partial<TestRectInput>): void {
  setElementLayout(element, { rect });
}

export function clearElementLayout(element: Element): void {
  layoutOverrides.delete(element);
}

/** Clear per-test layout overrides; called automatically before and after each UI test. */
export function resetLayoutMocks(): void {
  layoutOverrides = new WeakMap<Element, ElementLayoutOptions>();
}

function createRectList(rects: DOMRect[]): DOMRectList {
  const list = [...rects] as DOMRect[] & { item: (index: number) => DOMRect | null };
  list.item = (index: number) => list[index] ?? null;
  return list as unknown as DOMRectList;
}

function patchPrototype(name: keyof MutableElementPrototype, value: unknown): void {
  if (!originalDescriptors.has(name)) {
    originalDescriptors.set(name, Object.getOwnPropertyDescriptor(Element.prototype, name));
  }
  Object.defineProperty(Element.prototype, name, {
    configurable: true,
    writable: true,
    value,
  });
}

/** Install deterministic jsdom layout/visibility stubs. Called once per UI test file by setup. */
export function installLayoutMocks(): void {
  if (installed) return;
  installed = true;

  patchPrototype("getClientRects", function getClientRects(this: Element): DOMRectList {
    const rects = isElementVisible(this) ? [createTestRect(rectFor(this))] : [];
    return createRectList(rects);
  });

  patchPrototype("getBoundingClientRect", function getBoundingClientRect(this: Element): DOMRect {
    if (!isElementVisible(this)) {
      return createTestRect({ x: 0, y: 0, width: 0, height: 0 });
    }
    return createTestRect(rectFor(this));
  });

  patchPrototype("checkVisibility", function checkVisibility(this: Element): boolean {
    return isElementVisible(this);
  });
}

/** Restore the original jsdom Element prototype methods after a UI test file finishes. */
export function restoreLayoutMocks(): void {
  if (!installed) return;
  installed = false;
  for (const [name, descriptor] of originalDescriptors) {
    if (descriptor) {
      Object.defineProperty(Element.prototype, name, descriptor);
    } else {
      delete (Element.prototype as unknown as Record<PropertyKey, unknown>)[name];
    }
  }
  originalDescriptors.clear();
  resetLayoutMocks();
}
