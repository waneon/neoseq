// Back and Forward within the app, kept across a reload of the tab.

import { useRef } from "react";
import { useLocation, useNavigate, useNavigationType } from "react-router";
import { ArrowLeftIcon, ArrowRightIcon } from "lucide-react";
import { Button } from "@/ui/shadcn/button";
import { useI18n } from "../../i18n";

/** Browser history within the app; the router records each entry's index. */
export function BrowserHistory() {
  const { message } = useI18n();
  const navigate = useNavigate();
  const location = useLocation();
  const type = useNavigationType();
  const index = (window.history.state as { idx?: number } | null)?.idx ?? 0;
  // The tab's history outlives a reload, so the furthest entry it holds does too.
  const furthest = useRef({ key: location.key, index: Math.max(index, readFurthestEntry()) });
  if (furthest.current.key !== location.key) {
    // A push discards the forward entries; traversal and replacement keep them.
    furthest.current = {
      key: location.key,
      index: type === "PUSH" ? index : Math.max(furthest.current.index, index),
    };
    writeFurthestEntry(furthest.current.index);
  }
  return (
    <div className="topbar-browse">
      <Button
        size="icon"
        aria-label={message("shell.back")}
        disabled={index === 0}
        onClick={() => void navigate(-1)}
      >
        <ArrowLeftIcon aria-hidden />
      </Button>
      <Button
        size="icon"
        aria-label={message("shell.forward")}
        disabled={index >= furthest.current.index}
        onClick={() => void navigate(1)}
      >
        <ArrowRightIcon aria-hidden />
      </Button>
    </div>
  );
}

const FURTHEST_ENTRY_KEY = "neoseq.history-furthest";

function readFurthestEntry(): number {
  try {
    return Number(sessionStorage.getItem(FURTHEST_ENTRY_KEY) ?? 0) || 0;
  } catch {
    return 0;
  }
}

function writeFurthestEntry(index: number): void {
  try {
    sessionStorage.setItem(FURTHEST_ENTRY_KEY, String(index));
  } catch {
    // Without storage the forward control only forgets entries across reloads.
  }
}
