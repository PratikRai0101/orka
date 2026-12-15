import React from "react";
import * as Dialog from "@radix-ui/react-dialog";
import { XIcon } from "lucide-react";
import { motion } from "motion/react";
import { IconButton } from "./icon-button.js";
import { useUiMotion } from "./use-ui-motion.js";
import { ToastViewport, useToastEscape } from "./toasts.js";
import "./modal.css";

export type ModalSize = "compact" | "default" | "wide";

interface DialogEvents {
  onEscapeKeyDown?: (event: KeyboardEvent) => void;
  onCloseAutoFocus?: (event: Event) => void;
  onKeyDownCapture?: React.KeyboardEventHandler<HTMLDivElement>;
  dismissOnBackdrop?: boolean;
  backdropClassName?: string;
}

export interface ModalProps extends DialogEvents {
  title: string;
  heading?: string;
  onClose: () => void;
  size?: ModalSize;
  footer?: React.ReactNode;
  error?: string;
  fullWidthError?: boolean;
  closeButton?: boolean;
  closeLabel?: string;
  closeDisabled?: boolean;
  className?: string;
  children?: React.ReactNode;
  legacyFrame?: boolean;
}

export function Modal({
  title,
  heading,
  onClose,
  size = "default",
  footer,
  error,
  fullWidthError = false,
  closeButton = true,
  closeLabel = "Close",
  closeDisabled,
  className = "",
  children,
  legacyFrame = false,
  ...events
}: ModalProps) {
  const hasFooter = Boolean(footer || error);
  if (legacyFrame)
    return (
      <DialogFrame
        {...events}
        onClose={onClose}
        className={`modal toast-host-modal ${className}`.trim()}
      >
        <Dialog.Title className="sr-only">{title}</Dialog.Title>
        {children}
      </DialogFrame>
    );
  return (
    <DialogFrame
      {...events}
      onClose={onClose}
      accessibleLabel={heading ? title : undefined}
      onOpenAutoFocus={focusModalContent}
      className={`modal toast-host-modal ui-modal ui-modal--${size} ${className}`.trim()}
    >
      <div className="ui-modal-header">
        <Dialog.Title title={heading ?? title}>{heading ?? title}</Dialog.Title>
        {closeButton && (
          <IconButton
            icon={XIcon}
            size="sm"
            variant="tertiary"
            aria-label={closeLabel}
            title="Close"
            disabled={closeDisabled}
            onClick={onClose}
          />
        )}
      </div>
      <div className="ui-modal-body" data-has-footer={hasFooter || undefined}>
        {children}
      </div>
      {hasFooter && (
        <footer
          className="ui-modal-footer"
          data-full-width-error={error && fullWidthError ? true : undefined}
        >
          {error && (
            <p
              className="ui-modal-error"
              role="alert"
              title={error}
              tabIndex={fullWidthError ? 0 : undefined}
            >
              {error}
            </p>
          )}
          {footer}
        </footer>
      )}
    </DialogFrame>
  );
}

export function Drawer({
  title,
  onClose,
  className = "",
  children,
  ...events
}: DialogEvents & {
  title: string;
  onClose: () => void;
  className?: string;
  children: React.ReactNode;
}) {
  return (
    <DialogFrame
      {...events}
      onClose={onClose}
      className={`drawer ${className}`.trim()}
      entryScale={1}
    >
      <Dialog.Title className="sr-only">{title}</Dialog.Title>
      {children}
    </DialogFrame>
  );
}

function focusModalContent(event: Event) {
  const frame = event.currentTarget as HTMLElement;
  event.preventDefault();
  const candidates = frame.querySelectorAll<HTMLElement>(
    ":is(.ui-modal-body, .ui-modal-footer) :is(input, select, textarea, button, a[href], [tabindex])",
  );
  for (const candidate of Array.from(candidates)) {
    if (candidate.tabIndex < 0 || candidate.matches(":disabled")) continue;
    candidate.focus();
    if (document.activeElement === candidate) return;
  }
  frame.focus();
}

function DialogFrame({
  onClose,
  className,
  children,
  accessibleLabel,
  onOpenAutoFocus,
  onEscapeKeyDown,
  onCloseAutoFocus,
  onKeyDownCapture,
  dismissOnBackdrop = false,
  backdropClassName = "",
  entryScale = 0.97,
}: DialogEvents & {
  onClose: () => void;
  className: string;
  children: React.ReactNode;
  accessibleLabel?: string;
  onOpenAutoFocus?: (event: Event) => void;
  entryScale?: number;
}) {
  const { transition, reduced } = useUiMotion("--motion-duration-200");
  const [hostsToasts, setHostsToasts] = React.useState(
    reduced || entryScale === 1,
  );
  const dismissToastOnEscape = useToastEscape();
  const [returnFocusTo] = React.useState(() =>
    document.activeElement instanceof HTMLElement
      ? document.activeElement
      : null,
  );
  return (
    <Dialog.Root open onOpenChange={(value) => !value && onClose()}>
      <Dialog.Portal>
        <Dialog.Overlay
          asChild
          onPointerDown={
            dismissOnBackdrop
              ? (event) => {
                  if (
                    event.button === 0 &&
                    !event.defaultPrevented &&
                    event.target === event.currentTarget
                  )
                    onClose();
                }
              : undefined
          }
        >
          <motion.div
            className={`overlay-backdrop ${backdropClassName}`.trim()}
            initial={reduced ? false : { opacity: 0 }}
            animate={{ opacity: 1 }}
            transition={transition}
          />
        </Dialog.Overlay>
        <Dialog.Content
          asChild
          className={className}
          aria-describedby={undefined}
          {...(accessibleLabel && {
            "aria-label": accessibleLabel,
            "aria-labelledby": undefined,
          })}
          onKeyDownCapture={onKeyDownCapture}
          onOpenAutoFocus={onOpenAutoFocus}
          onEscapeKeyDown={(event) => {
            if (!dismissToastOnEscape(event)) onEscapeKeyDown?.(event);
          }}
          onCloseAutoFocus={(event) => {
            onCloseAutoFocus?.(event);
            if (event.defaultPrevented) return;
            event.preventDefault();
            returnFocusTo?.focus();
          }}
        >
          <motion.div
            initial={reduced ? false : { opacity: 0, scale: entryScale }}
            animate={{ opacity: 1, scale: 1 }}
            transition={transition}
            onAnimationComplete={() => setHostsToasts(true)}
          >
            {children}
            {hostsToasts && <ToastViewport modal />}
          </motion.div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
