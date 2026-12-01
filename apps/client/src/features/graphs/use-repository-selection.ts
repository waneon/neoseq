// The repositories the picker offers and the one it shows.
//
// The chosen repository is remembered in localStorage and nowhere else; which
// repository is shown is derived from it and the current directory on every
// render, so a remembered repository that is gone reads as the local one
// without a second copy of the choice to reset.

import { useCallback, useEffect, useState } from "react";
import {
  listRepositories,
  LOCAL_REPOSITORY_ID,
  subscribeRepositoryDirectory,
  type Repository,
} from "../../repositories/directory";

const SELECTED_REPOSITORY_KEY = "neoseq.selected-repository.v1";

/** The remembered repository while it exists, and otherwise the first, which is always this browser. */
export function shownRepository(
  repositories: readonly Repository[],
  selectedId: string,
): Repository {
  return repositories.find((repository) => repository.id === selectedId) ?? repositories[0];
}

function rememberedRepository(): string {
  try {
    return localStorage.getItem(SELECTED_REPOSITORY_KEY) ?? LOCAL_REPOSITORY_ID;
  } catch {
    return LOCAL_REPOSITORY_ID;
  }
}

export function useRepositorySelection(): {
  repositories: Repository[];
  selected: Repository;
  choose: (repositoryId: string) => void;
  /** Rereads the directory after this tab changed it. */
  refresh: () => void;
} {
  const [repositories, setRepositories] = useState<Repository[]>(listRepositories);
  const [selectedId, setSelectedId] = useState(rememberedRepository);

  // Another tab's change arrives as a storage event; this tab's own changes
  // are reread by whoever made them.
  useEffect(() => subscribeRepositoryDirectory(() => setRepositories(listRepositories())), []);

  const choose = useCallback((repositoryId: string) => {
    try {
      localStorage.setItem(SELECTED_REPOSITORY_KEY, repositoryId);
    } catch {
      // The choice still holds for this visit.
    }
    setSelectedId(repositoryId);
  }, []);
  const refresh = useCallback(() => setRepositories(listRepositories()), []);

  return { repositories, selected: shownRepository(repositories, selectedId), choose, refresh };
}
