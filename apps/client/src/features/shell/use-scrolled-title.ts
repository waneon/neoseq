// The name of the document header the reader has scrolled past.

import { useEffect, useState } from "react";

/**
 * The name of the document header the reader has scrolled past, so the bar can
 * say where they are; a continuous journal changes it day by day.
 */
export function useScrolledTitle(route: string): string | null {
  const [title, setTitle] = useState<string | null>(null);
  useEffect(() => {
    setTitle(null);
    const onScroll = (event: Event) => {
      const scroller = event.target;
      if (!(scroller instanceof HTMLElement) || !scroller.classList.contains("page-scroll")) return;
      const top = scroller.getBoundingClientRect().top + 8;
      let current: string | null = null;
      for (const header of scroller.querySelectorAll<HTMLElement>("[data-scroll-title]")) {
        const box = header.getBoundingClientRect();
        if (box.top > top) break;
        current = box.bottom < top ? (header.dataset.scrollTitle ?? null) : null;
      }
      setTitle(current);
    };
    document.addEventListener("scroll", onScroll, { capture: true, passive: true });
    return () => document.removeEventListener("scroll", onScroll, { capture: true });
  }, [route]);
  return title;
}
