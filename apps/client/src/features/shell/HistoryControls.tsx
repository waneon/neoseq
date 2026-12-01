// Undo and redo in the top bar.

import { Button } from "@/ui/shadcn/button";
import { Kbd } from "@/ui/kbd";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/ui/shadcn/tooltip";
import type { Command as PaletteCommand } from "../commands/registry";

/** History controls share the command palette's actions and availability. */
export function HistoryControls({ commands }: { commands: PaletteCommand[] }) {
  return (
    <>
      {["undo", "redo"].map((id) => {
        const command = commands.find((entry) => entry.id === id);
        if (!command) return null;
        return (
          <Tooltip key={id}>
            <TooltipTrigger>
              <Button
                size="icon"
                aria-label={command.label}
                disabled={Boolean(command.disabledReason)}
                data-testid={`topbar-${id}`}
                onClick={() => void command.run()}
              >
                {command.icon}
              </Button>
            </TooltipTrigger>
            <TooltipContent>
              {command.disabledReason ?? command.label}
              {command.binding && <Kbd parts={command.binding} plain />}
            </TooltipContent>
          </Tooltip>
        );
      })}
    </>
  );
}
