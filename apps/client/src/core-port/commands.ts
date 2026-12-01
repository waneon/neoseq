import type { Command, CommandEnvelope } from "../generated/domain";
import { randomUUID } from "@/lib/crypto";

export type {
  Command,
  CommandEnvelope,
  CommandResult,
  HistoryEffect,
  InlineContent,
  BlockContentSplice,
  PropertyChange,
  SplitPlacement,
  EntityId as EntityRef,
  PropertyOwner as PropertyOwnerRef,
  QueryOwner as QueryOwnerRef,
} from "../generated/domain";

export function envelope(graphId: string, command: Command): CommandEnvelope {
  return { graph_id: graphId, command_id: randomUUID(), command };
}

/**
 * One visible gesture as one command: a lone command as itself, several as a
 * batch the core preflights, commits, and undoes as one state.
 */
export function oneCommand(commands: readonly Command[]): Command {
  return commands.length === 1 ? commands[0] : { type: "batch", commands: [...commands] };
}
