// Provisional block identities.
//
// The core names a block only once it has created it, and it runs behind an
// asynchronous queue. A surface that must show and address a new block at once
// (Enter, then typing, Tab, a slash choice, undo) reserves a provisional id
// instead. Every command naming that id waits in the same serialized queue as
// the command that creates the block, so by the time it is sent the real id is
// known and substituted here. Surfaces therefore address a block the same way
// whether or not it exists yet, and never replay intents themselves.

import type { Command, EntityRef, PropertyOwnerRef, QueryOwnerRef } from "./commands";

const PREFIX = "provisional:";

export function isProvisional(id: string): boolean {
  return id.startsWith(PREFIX);
}

/** Thrown when a command names a provisional block whose creation failed. */
export class ProvisionalBlockMissing extends Error {
  constructor(readonly id: string) {
    super("The block this edit names was never created.");
  }
}

export class ProvisionalBlocks {
  private sequence = 0;
  /** Settled reservations: the created block id, or null when creation failed. */
  private readonly settled = new Map<string, string | null>();
  /** The reservation each created block answers to. */
  private readonly reservations = new Map<string, string>();
  private readonly waiting = new Map<string, Array<(id: string | null) => void>>();
  private readonly listeners = new Set<(id: string, created: string) => void>();
  private readonly announced = new Set<string>();
  /** Created reservations the next published snapshot first contains. */
  private unannounced: string[] = [];

  reserve(): string {
    this.sequence += 1;
    return `${PREFIX}${this.sequence}`;
  }

  /** The created id for a settled reservation; any other id is returned as is. */
  resolve(id: string): string {
    if (!isProvisional(id)) return id;
    const settled = this.settled.get(id);
    if (settled === undefined || settled === null) throw new ProvisionalBlockMissing(id);
    return settled;
  }

  /** The created id once known, `undefined` while pending, `null` after failure. */
  peek(id: string): string | null | undefined {
    return isProvisional(id) ? this.settled.get(id) : id;
  }

  /** The reservation a created block answers to, if it was created from one. */
  reservationOf(blockId: string): string | undefined {
    return this.reservations.get(blockId);
  }

  /**
   * Records what a reservation resolves to as soon as the core has answered,
   * so commands queued behind its creation can name the created block. A
   * created block is announced with the next snapshot the session publishes.
   */
  settle(id: string, created: string | null): void {
    this.settled.set(id, created);
    if (created === null) {
      this.notifyWaiting(id, null);
      return;
    }
    this.reservations.set(created, id);
    this.unannounced.push(id);
  }

  /**
   * Called inside the notification that publishes a new snapshot, so no
   * observer sees a created block without knowing what it replaced.
   */
  announceSettled(): void {
    for (const id of this.unannounced.splice(0)) this.announce(id);
  }

  /** Tells views a reserved block is now published, so they can adopt it. */
  private announce(id: string): void {
    const created = this.settled.get(id);
    if (!created || this.announced.has(id)) return;
    this.announced.add(id);
    for (const listener of this.listeners) listener(id, created);
    this.notifyWaiting(id, created);
  }

  private notifyWaiting(id: string, created: string | null): void {
    for (const listener of this.waiting.get(id) ?? []) listener(created);
    this.waiting.delete(id);
  }

  /** Called synchronously when a reservation's block is created. */
  onCreated(listener: (id: string, created: string) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  /**
   * Resolves once the created block is published, or with null when creation
   * failed. Real ids resolve immediately.
   */
  whenSettled(id: string): Promise<string | null> {
    if (!isProvisional(id)) return Promise.resolve(id);
    if (this.announced.has(id)) return Promise.resolve(this.settled.get(id) ?? null);
    if (this.settled.get(id) === null) return Promise.resolve(null);
    return new Promise((resolve) => {
      const listeners = this.waiting.get(id) ?? [];
      listeners.push(resolve);
      this.waiting.set(id, listeners);
    });
  }

  /** The command with every block id it names resolved. */
  resolveCommand(command: Command): Command {
    return mapBlockIds(command, (id) => this.resolve(id));
  }
}

/** Rewrites every block id a command names. Exhaustive over the command union. */
export function mapBlockIds(command: Command, map: (id: string) => string): Command {
  const nullable = (id: string | null) => (id === null ? null : map(id));
  switch (command.type) {
    case "insert_block":
      return { ...command, parent: nullable(command.parent) };
    case "split_block":
    case "edit_markdown":
    case "splice_markdown":
    case "splice_block_content":
      return { ...command, block_id: map(command.block_id) };
    case "merge_block_backward":
      return {
        ...command,
        block_id: map(command.block_id),
        ...(command.target === undefined ? {} : { target: map(command.target) }),
      };
    case "insert_outline":
    case "paste_outline":
      return { ...command, parent: nullable(command.parent), replace: nullable(command.replace) };
    case "splice_markdowns":
    case "splice_block_contents":
      return {
        ...command,
        splices: command.splices.map((splice) => ({ ...splice, block_id: map(splice.block_id) })),
      } as Command;
    case "move_blocks":
      return {
        ...command,
        block_ids: command.block_ids.map(map),
        parent: nullable(command.parent),
        after: nullable(command.after),
      };
    case "indent_blocks":
    case "outdent_blocks":
    case "delete_blocks":
      return { ...command, block_ids: command.block_ids.map(map) };
    case "ensure_property":
    case "set_property":
    case "set_properties":
    case "clear_property_values":
    case "remove_property":
    case "add_repeated_property":
    case "remove_repeated_property":
      return { ...command, owner: mapOwner(command.owner, map) };
    case "set_query_source":
    case "splice_query_source":
    case "set_query_plan":
    case "put_query_view":
    case "remove_query_view":
    case "set_query_default_view":
      return { ...command, owner: mapOwner(command.owner, map) };
    case "add_tag":
    case "remove_tag":
      return { ...command, entity: mapOwner(command.entity, map) };
    case "batch":
      return { ...command, commands: command.commands.map((entry) => mapBlockIds(entry, map)) };
    case "set_entity_kind":
    case "ensure_page":
    case "ensure_journal":
    case "rename_page":
    case "delete_page":
    case "restore_page":
    case "ensure_tag":
    case "rename_tag":
    case "delete_tag":
    case "restore_tag":
    case "create_default_query":
    case "rename_default_query":
    case "move_default_query":
    case "delete_default_query":
    case "undo":
    case "redo":
      return command;
    default:
      return unreachable(command);
  }
}

function mapOwner<T extends EntityRef | PropertyOwnerRef | QueryOwnerRef>(
  owner: T,
  map: (id: string) => string,
): T {
  return owner.kind === "block" ? { ...owner, id: map(owner.id) } : owner;
}

function unreachable(command: never): never {
  throw new Error(`unhandled command ${JSON.stringify(command)}`);
}
