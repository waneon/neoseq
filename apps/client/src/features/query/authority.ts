// What a query surface may write, kept apart from what it shows.
//
// Identity is not authority. A managed surface authors the question and
// manages its collection of saved views; a presented surface may only shape
// the view it shows. Keeping the three write ports separate makes a definition
// write from a presented surface fail loudly instead of looking like a
// successful no-op, while every role shares the same saved-view command path.

import type { Command, QueryOwnerRef } from "../../core-port/commands";
import type { GraphSession } from "../../core-port/session";
import type { PropertyDocument } from "../../core-port/snapshot";
import type { QueryPlan } from "../../entities/query-plan";

export type QueryBinding =
  | {
      /** This surface authors the query and manages its saved views. */
      kind: "managed";
      owner: QueryOwnerRef;
      /** Absent while a seeded query has not yet been shaped. */
      document: PropertyDocument | undefined;
      seedPlan?: QueryPlan;
    }
  | {
      /** This surface reads the query and shapes only its current saved view. */
      kind: "presented";
      owner: QueryOwnerRef;
      /** A presented query already exists; only a managed surface may create it. */
      document: PropertyDocument;
      seedPlan?: never;
    };

type OwnedCommand = (owner: QueryOwnerRef) => Command;

export interface QueryAuthority {
  /** The question itself. */
  canEditDefinition: boolean;
  /** The collection of saved views around the current one. */
  canManageViews: boolean;
  /** Layout belongs where the answer is read, in either surface role. */
  canEditCurrentView: boolean;
  writeDefinition(command: OwnedCommand): Promise<void>;
  writeCurrentView(command: OwnedCommand): Promise<void>;
  writeViewCollection(command: OwnedCommand): Promise<void>;
  /** Several collection writes as one undoable step. */
  writeViewCollectionBatch(commands: (owner: QueryOwnerRef) => Command[]): Promise<void>;
}

export function queryAuthority(
  session: GraphSession,
  binding: QueryBinding,
  readonly: boolean,
): QueryAuthority {
  const managed = binding.kind === "managed" && !readonly;
  const execute = (command: OwnedCommand): Promise<void> =>
    session.execute(command(binding.owner)).then(() => undefined);
  const guarded =
    (allowed: boolean, refusal: string) =>
    (command: OwnedCommand): Promise<void> =>
      allowed ? execute(command) : Promise.reject(new Error(refusal));
  return {
    canEditDefinition: managed,
    canManageViews: managed,
    canEditCurrentView: !readonly,
    writeDefinition: guarded(managed, "query definition is not writable"),
    writeCurrentView: guarded(!readonly, "query view is not writable"),
    writeViewCollection: guarded(managed, "query views are not manageable"),
    writeViewCollectionBatch: (commands) => {
      if (!managed) return Promise.reject(new Error("query views are not manageable"));
      const next = commands(binding.owner);
      if (next.length === 0) return Promise.resolve();
      return session
        .execute(next.length === 1 ? next[0] : { type: "batch", commands: next })
        .then(() => undefined);
    },
  };
}
