import { EllipsisIcon } from "lucide-react";
import React, { useState } from "react";
import * as Popover from "@radix-ui/react-popover";
import { IconButton } from "../ui/icon-button.js";

export interface ActionPopoverProps {
  trigger: React.ReactElement;
  label: string;
  align?: "start" | "end";
  className?: string;
  onOpenChange?: (open: boolean) => void;
  children: React.ReactNode;
}

export function ActionPopover({
  trigger,
  label,
  align = "end",
  className = "",
  onOpenChange,
  children,
}: ActionPopoverProps) {
  const [open, setOpen] = useState(false);
  return (
    <Popover.Root
      open={open}
      onOpenChange={(value) => {
        setOpen(value);
        onOpenChange?.(value);
      }}
    >
      <Popover.Trigger asChild>{trigger}</Popover.Trigger>
      <Popover.Portal>
        <Popover.Content
          className={`resource-actions-popover ${className}`.trim()}
          sideOffset={6}
          align={align}
          aria-label={label}
          onClick={(event) => {
            if (
              !(event.target as HTMLElement).closest("[data-keep-open]") &&
              (event.target as HTMLElement).closest("button:not(:disabled)")
            )
              setOpen(false);
          }}
        >
          {children}
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}

export function ResourceActions({ children }: { children: React.ReactNode }) {
  return (
    <ActionPopover
      label="Resource actions"
      trigger={
        <IconButton
          icon={EllipsisIcon}
          size="sm"
          variant="tertiary"
          aria-label="More resource actions"
        />
      }
    >
      {children}
    </ActionPopover>
  );
}
