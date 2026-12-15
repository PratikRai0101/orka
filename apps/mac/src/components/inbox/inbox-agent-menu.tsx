import { Icon } from "../ui/icon.js";
import { ItemMenuButton } from "../ui/item-menu.js";
import { InboxAgentIcon, InboxDestinationIcon } from "./inbox-icons.js";
import type { InboxAssignableAgent } from "./use-inbox.js";

export function InboxAgentMenu({
  agents,
  disabled,
  onAssign,
}: {
  agents: InboxAssignableAgent[];
  disabled: boolean;
  onAssign: (agentConnectionId: string) => void;
}) {
  return (
    <ItemMenuButton
      label="Assign to agent"
      contentClassName="inbox-agent-menu"
      disabled={disabled}
      actions={agents.map(({ id, name }) => ({
        id,
        label: name,
        icon: InboxAgentIcon,
        restoreFocus: false,
        onSelect: () => onAssign(id),
      }))}
    >
      Assign to agent <Icon icon={InboxDestinationIcon} size="xs" />
    </ItemMenuButton>
  );
}
