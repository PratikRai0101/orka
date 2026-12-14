import { ChevronRightIcon, EllipsisIcon } from "lucide-react";
import React, { useRef, useState } from "react";
import * as ContextMenu from "@radix-ui/react-context-menu";
import * as DropdownMenu from "@radix-ui/react-dropdown-menu";
import { Button } from "./button.js";
import { IconButton } from "./icon-button.js";
import type { IconGlyph } from "./icons.js";
import { hasNativeTextMenu } from "../../hooks/use-web-view-menu-policy.js";
import "./item-menu.css";

export const ITEM_MENU_CAP = 8;

export interface ItemMenuAction {
  id: string;
  label: string;
  icon: IconGlyph;
  group?: string;
  onSelect: () => void;
  disabled?: boolean;
  reason?: string;
  danger?: boolean;
  separator?: boolean;
  children?: ItemMenuAction[];
  restoreFocus?: boolean;
}

function separators(actions: ItemMenuAction[]) {
  let group: string | undefined;
  return actions.map((action, index) => {
    const changed =
      action.group !== undefined &&
      group !== undefined &&
      action.group !== group;
    group = action.group ?? group;
    return index > 0 && (Boolean(action.separator) || changed);
  });
}

function ActionLabel({ action }: { action: ItemMenuAction }) {
  return (
    <>
      <action.icon className="item-menu-icon" size={16} aria-hidden />
      <span className="item-menu-label">{action.label}</span>
    </>
  );
}

function MenuItems({
  actions,
  contextual,
  onSelect,
}: {
  actions: ItemMenuAction[];
  contextual: boolean;
  onSelect: (action: ItemMenuAction) => void;
}) {
  const Menu = contextual ? ContextMenu : DropdownMenu;
  const separated = separators(actions);
  return actions.map((action, index) => (
    <React.Fragment key={action.id}>
      {separated[index] && <Menu.Separator className="item-menu-separator" />}
      {action.children?.length ? (
        <Menu.Sub>
          <Menu.SubTrigger
            className="item-menu-action"
            disabled={action.disabled}
            title={action.reason}
          >
            <ActionLabel action={action} />
            <ChevronRightIcon size={14} aria-hidden="true" />
          </Menu.SubTrigger>
          <Menu.Portal>
            <Menu.SubContent
              className="item-menu-content"
              collisionPadding={10}
              sideOffset={4}
              onClick={(event) => event.stopPropagation()}
              onKeyDown={(event) => event.stopPropagation()}
            >
              <MenuItems
                actions={action.children}
                contextual={contextual}
                onSelect={onSelect}
              />
            </Menu.SubContent>
          </Menu.Portal>
        </Menu.Sub>
      ) : (
        <Menu.Item
          className="item-menu-action"
          data-danger={action.danger || undefined}
          disabled={action.disabled}
          title={action.reason}
          onSelect={() => {
            onSelect(action);
            action.onSelect();
          }}
        >
          <ActionLabel action={action} />
        </Menu.Item>
      )}
    </React.Fragment>
  ));
}

function swallowDismissingClick() {
  let timer = 0;
  const stop = (event: Event) => {
    event.preventDefault();
    event.stopPropagation();
    disarm();
  };
  const settle = () => {
    window.clearTimeout(timer);
    timer = window.setTimeout(disarm);
  };
  const listeners = {
    click: stop,
    pointerup: settle,
    pointercancel: settle,
    pointerdown: disarm,
    keydown: disarm,
  };
  function disarm() {
    window.clearTimeout(timer);
    for (const [type, listener] of Object.entries(listeners))
      document.removeEventListener(type, listener, true);
  }
  for (const [type, listener] of Object.entries(listeners))
    document.addEventListener(type, listener, true);
}

const fadingOverlays = ".item-menu-content, .resource-actions-popover";
const scrollOffsets = new WeakMap<Element, number>();

function fadeOutClosedOverlays(records: MutationRecord[]) {
  for (const { removedNodes, previousSibling: previous } of records)
    for (const node of removedNodes) {
      const overlay = node instanceof HTMLElement && node.firstElementChild;
      if (!overlay || node.hasAttribute("inert")) continue;
      if (!overlay.matches(fadingOverlays)) continue;
      const copy = node.cloneNode(true) as HTMLElement;
      copy.setAttribute("inert", "");
      copy.setAttribute("aria-hidden", "true");
      for (const element of copy.querySelectorAll("[id]"))
        element.removeAttribute("id");
      if (!("inert" in HTMLElement.prototype)) {
        // The fade is visual only, including on older WebKit without inert.
        for (const element of copy.querySelectorAll<HTMLElement>(
          "[tabindex], [autofocus], [contenteditable], a[href], button, input, select, textarea",
        )) {
          element.removeAttribute("autofocus");
          element.tabIndex = -1;
        }
      }
      const after = previous?.parentNode === document.body;
      document.body.insertBefore(copy, after ? previous.nextSibling : null);
      const fading = copy.firstElementChild!;
      fading.setAttribute("data-state", "closed");
      fading.scrollTop = scrollOffsets.get(overlay) ?? 0;
      void Promise.allSettled(
        fading.getAnimations().map((animation) => animation.finished),
      ).then(() => copy.remove());
    }
}

if (typeof Element !== "undefined" && "getAnimations" in Element.prototype) {
  new MutationObserver(fadeOutClosedOverlays).observe(document.body, {
    childList: true,
  });
  document.addEventListener(
    "scroll",
    ({ target }) => {
      if (target instanceof Element && target.matches(fadingOverlays))
        scrollOffsets.set(target, target.scrollTop);
    },
    true,
  );
}

export function ItemContextMenu({
  actions,
  label,
  children,
  disabled = false,
  onOpenChange,
}: {
  actions: ItemMenuAction[];
  label: string;
  children: React.ReactElement;
  disabled?: boolean;
  onOpenChange?: (open: boolean) => void;
}) {
  const trigger = useRef<HTMLSpanElement>(null);
  const selected = useRef(false);
  const [open, setOpen] = useState(false);
  if (!actions.length) return children;
  return (
    <ContextMenu.Root
      modal={false}
      onOpenChange={(value) => {
        setOpen(value);
        if (value) selected.current = false;
        onOpenChange?.(value);
      }}
    >
      <ContextMenu.Trigger
        asChild
        ref={trigger}
        disabled={disabled}
        data-item-menu-open={open ? "" : undefined}
        onClickCapture={(event) => {
          if (event.ctrlKey) {
            event.preventDefault();
            event.stopPropagation();
          }
        }}
        onContextMenuCapture={(event) => {
          if (hasNativeTextMenu(event.target)) event.stopPropagation();
        }}
        onKeyDown={(event) => {
          if (
            !disabled &&
            !hasNativeTextMenu(event.target) &&
            (event.key === "ContextMenu" ||
              (event.shiftKey && event.key === "F10"))
          ) {
            event.preventDefault();
            event.stopPropagation();
            const bounds = event.currentTarget.getBoundingClientRect();
            event.currentTarget.dispatchEvent(
              new MouseEvent("contextmenu", {
                bubbles: true,
                cancelable: true,
                clientX: bounds.left + 8,
                clientY: bounds.bottom,
              }),
            );
          }
        }}
      >
        {children}
      </ContextMenu.Trigger>
      <ContextMenu.Portal>
        <ContextMenu.Content
          className="item-menu-content"
          aria-label={label}
          collisionPadding={10}
          onPointerDownOutside={swallowDismissingClick}
          onClick={(event) => event.stopPropagation()}
          onKeyDown={(event) => event.stopPropagation()}
          onCloseAutoFocus={(event) => {
            event.preventDefault();
            if (!selected.current) {
              const element = trigger.current;
              const target = element?.matches("button, [tabindex]")
                ? element
                : element?.querySelector<HTMLElement>(
                    "button[data-resource-id], button, [tabindex]",
                  );
              target?.focus();
            }
          }}
        >
          <MenuItems
            actions={actions}
            contextual
            onSelect={(action) => {
              selected.current = action.restoreFocus === false;
            }}
          />
        </ContextMenu.Content>
      </ContextMenu.Portal>
    </ContextMenu.Root>
  );
}

export function ItemMenuButton({
  actions,
  label,
  children,
  contentClassName,
  disabled,
  size = "sm",
  triggerRef,
  onOpenChange,
}: {
  actions: ItemMenuAction[];
  label: string;
  children?: React.ReactNode;
  contentClassName?: string;
  disabled?: boolean;
  size?: "sm" | "md" | "lg";
  triggerRef?: React.Ref<HTMLButtonElement>;
  onOpenChange?: (open: boolean) => void;
}) {
  const selected = useRef(false);
  return (
    <DropdownMenu.Root
      modal={false}
      onOpenChange={(open) => {
        if (open) selected.current = false;
        onOpenChange?.(open);
      }}
    >
      <DropdownMenu.Trigger
        asChild
        ref={triggerRef}
        disabled={disabled || !actions.length}
        onPointerDown={(event) => event.stopPropagation()}
        onClick={(event) => event.stopPropagation()}
      >
        {children ? (
          <Button size={size} aria-label={label}>
            {children}
          </Button>
        ) : (
          <IconButton
            icon={EllipsisIcon}
            variant="tertiary"
            size={size}
            aria-label={label}
          />
        )}
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content
          className={
            contentClassName
              ? `item-menu-content ${contentClassName}`
              : "item-menu-content"
          }
          aria-label={label}
          align="end"
          sideOffset={5}
          collisionPadding={10}
          onPointerDownOutside={swallowDismissingClick}
          onClick={(event) => event.stopPropagation()}
          onKeyDown={(event) => event.stopPropagation()}
          onCloseAutoFocus={(event) => {
            if (selected.current) event.preventDefault();
          }}
        >
          <MenuItems
            actions={actions}
            contextual={false}
            onSelect={(action) => {
              selected.current = action.restoreFocus === false;
            }}
          />
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}
