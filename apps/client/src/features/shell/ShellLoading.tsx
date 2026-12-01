// The shell while a graph opens.

import { useEffect, useState } from "react";
import { Loader2Icon } from "lucide-react";
import { useI18n } from "../../i18n";

/**
 * A flicker-free loading state: renders nothing for a short grace period, then
 * fades in a quiet spinner only if the open is genuinely slow. Fast local
 * opens (the common case) show no loading screen at all.
 */
export function ShellLoading() {
  const { message } = useI18n();
  const [show, setShow] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setShow(true), 220);
    return () => clearTimeout(timer);
  }, []);

  return (
    <div className="shell-loading" role="status" aria-busy="true">
      {show && (
        <>
          <Loader2Icon className="spinner" aria-hidden />
          <p>{message("graph.loading")}</p>
        </>
      )}
    </div>
  );
}
