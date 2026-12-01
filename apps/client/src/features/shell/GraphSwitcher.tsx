// The graph name at the head of the rail and the menu it opens.

import { useState } from "react";
import { ChevronDownIcon, CloudIcon } from "lucide-react";
import { renameGraph } from "../../core-port/directory";
import { LogoMark } from "../../ui/brand";
import { Input } from "@/ui/shadcn/input";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuShortcut,
  DropdownMenuTrigger,
} from "@/ui/shadcn/dropdown-menu";
import { useCommands } from "../commands/context";
import { Shortcut } from "../commands/Shortcut";
import { useShortcutBindings } from "../commands/shortcuts";
import { useI18n } from "../../i18n";

export function GraphSwitcher({
  repositoryId,
  graphId,
  name,
  remote,
  canManageMembers,
  onManageMembers,
  onExit,
}: {
  repositoryId: string;
  graphId: string;
  name: string;
  remote: boolean;
  canManageMembers: boolean;
  onManageMembers: () => void;
  onExit: () => void;
}) {
  const { message } = useI18n();
  const bridge = useCommands();
  const bindings = useShortcutBindings();
  const [renaming, setRenaming] = useState(false);
  const [draft, setDraft] = useState(name);

  if (renaming) {
    return (
      <form
        className="px-1 py-0.5"
        onSubmit={(event) => {
          event.preventDefault();
          if (draft.trim()) renameGraph(repositoryId, graphId, draft.trim());
          setRenaming(false);
        }}
      >
        <Input
          aria-label={message("graph.graphName")}
          autoFocus
          value={draft}
          onChange={(event) => setDraft(event.target.value)}
          onBlur={() => {
            if (draft.trim()) renameGraph(repositoryId, graphId, draft.trim());
            setRenaming(false);
          }}
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              setDraft(name);
              setRenaming(false);
            }
          }}
        />
      </form>
    );
  }

  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <button
          className="rail-switcher"
          data-testid="graph-switcher"
          aria-label={message(remote ? "shell.sharedGraphNamed" : "shell.graphNamed", { name })}
        >
          <LogoMark className="rail-switcher-mark" />
          <span className="name">{name}</span>
          {remote && <CloudIcon className="rail-switcher-remote" aria-hidden />}
          <ChevronDownIcon className="rail-switcher-chevron" aria-hidden />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start">
        {!remote && (
          <DropdownMenuItem
            onSelect={() => {
              setDraft(name);
              setRenaming(true);
            }}
          >
            {message("graph.rename")}
          </DropdownMenuItem>
        )}
        <DropdownMenuItem onSelect={() => bridge.openSettings("graph")}>
          {message("graph.settings")}
          <DropdownMenuShortcut>
            <Shortcut binding={bindings.settings} plain />
          </DropdownMenuShortcut>
        </DropdownMenuItem>
        {canManageMembers && (
          <DropdownMenuItem onSelect={onManageMembers}>
            {message("graph.manageMembers")}
          </DropdownMenuItem>
        )}
        <DropdownMenuSeparator />
        <DropdownMenuItem onSelect={onExit}>{message("graph.allGraphs")}</DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
