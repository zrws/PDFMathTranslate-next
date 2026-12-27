import { Tooltip } from '@base-ui/react/tooltip';
import type { ReactElement } from 'react';

// The real button stays in the tab order, even in the native title bar.
export function ActionHint({ label, shortcut, children }: {
  label: string;
  shortcut?: string;
  children: ReactElement;
}) {
  return <Tooltip.Root>
    <Tooltip.Trigger render={children} />
    <Tooltip.Portal>
      <Tooltip.Positioner sideOffset={7} collisionPadding={8} className="z-[90]">
        <Tooltip.Popup className="action-hint">
          {label}
          {shortcut && <kbd>{shortcut}</kbd>}
        </Tooltip.Popup>
      </Tooltip.Positioner>
    </Tooltip.Portal>
  </Tooltip.Root>;
}
