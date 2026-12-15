import { isTauri } from "@tauri-apps/api/core";
import type { MouseEvent, ReactNode } from "react";
import { invoke } from "../platform/product-command.js";
import { useToasts } from "./toasts.js";

export function WebLink({
  href,
  children,
}: {
  href?: string;
  children?: ReactNode;
}) {
  const { notify } = useToasts();
  if (!href || !/^https?:\/\//i.test(href))
    return <span title={href}>{children}</span>;
  const open = (event: MouseEvent<HTMLAnchorElement>) => {
    if (event.button > 1 || !isTauri()) return;
    event.preventDefault();
    void invoke("open_web_link", { url: href }).catch(() =>
      notify({
        kind: "error",
        title: "Couldn’t open the link in your browser.",
      }),
    );
  };
  return (
    <a
      href={href}
      target="_blank"
      rel="noopener noreferrer"
      onClick={open}
      onAuxClick={open}
    >
      {children}
    </a>
  );
}

const legal = {
  terms: "https://www.thencee.com/docs/terms",
  privacy: "https://www.thencee.com/docs/privacy",
} as const;

export function LegalLink({
  document,
  onOpen,
  onFail,
  children,
}: {
  document: keyof typeof legal;
  onOpen?: () => void;
  onFail?: () => void;
  children: ReactNode;
}) {
  const { notify } = useToasts();
  const open = (event: MouseEvent<HTMLAnchorElement>) => {
    if (event.button > 1 || !isTauri()) return;
    event.preventDefault();
    onOpen?.();
    void invoke("open_legal_link", { document }).catch(() => {
      onFail?.();
      notify({
        kind: "error",
        title: "Couldn’t open the link in your browser.",
      });
    });
  };
  return (
    <a
      href={legal[document]}
      target="_blank"
      rel="noopener noreferrer"
      onClick={open}
      onAuxClick={open}
    >
      {children}
    </a>
  );
}
