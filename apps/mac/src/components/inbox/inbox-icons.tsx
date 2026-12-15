import {
  ChevronDownIcon,
  ChevronLeftIcon,
  CpuIcon,
  InboxIcon,
  LockIcon,
  PeopleIcon,
  PlusIcon,
  SyncIcon,
  XIcon,
  type OcticonProps,
} from "@primer/octicons-react";
import type { ComponentType } from "react";
import type { IconGlyph } from "../ui/icons.js";

function adaptIcon(Glyph: ComponentType<OcticonProps>): IconGlyph {
  return function InboxGlyph({ size, ...props }) {
    return <Glyph {...props} size={Number(size) || 16} children={undefined} />;
  };
}

export const InboxTrayIcon = adaptIcon(InboxIcon);
export const InboxPrivateIcon = adaptIcon(LockIcon);
export const InboxTeamIcon = adaptIcon(PeopleIcon);
export const InboxComposeIcon = adaptIcon(PlusIcon);
export const InboxDestinationIcon = adaptIcon(ChevronDownIcon);
export const InboxBackIcon = adaptIcon(ChevronLeftIcon);
export const InboxCloseIcon = adaptIcon(XIcon);
export const InboxRefreshIcon = adaptIcon(SyncIcon);
export const InboxAgentIcon = adaptIcon(CpuIcon);
