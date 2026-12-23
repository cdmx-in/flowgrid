// The questions and the drawer of the Jenkins pages are the shared Dialog and Drawer (dialog.tsx).
import { type ReactNode, useCallback, useRef, useState } from "react";
import { ConfirmDialog, Drawer } from "./dialog";

export interface AskOptions { title: string; message: ReactNode; action: string; danger?: boolean }

/** `const [ask, node] = useMigrateConfirm()`: render `node`, then `if (await ask({...})) ...`. */
export function useMigrateConfirm() {
  const [asking, setAsking] = useState<(AskOptions & { resolve: (yes: boolean) => void }) | null>(null);
  const busy = useRef(false);
  const ask = useCallback((options: AskOptions) => new Promise<boolean>((resolve) => {
    // A second question while one is open is a no.
    if (busy.current) return resolve(false);
    busy.current = true;
    setAsking({ ...options, resolve });
  }), []);
  const end = (yes: boolean) => {
    asking?.resolve(yes);
    busy.current = false;
    setAsking(null);
  };
  const node = (
    <ConfirmDialog open={!!asking} title={asking?.title ?? ""} confirm={asking?.action} tone={asking?.danger ? "danger" : "default"}
      onConfirm={() => end(true)} onClose={() => end(false)}>
      <div>{asking?.message}</div>
    </ConfirmDialog>
  );
  return [ask, node] as const;
}

/** A panel from the right edge: a title, a body that scrolls, and a footer that stays. */
export function MigrateDrawer({ title, onClose, children, footer }: {
  title: string; onClose: () => void; children: ReactNode; footer: ReactNode;
}) {
  return (
    <Drawer open onClose={onClose} title={title} size="lg" footer={footer}>
      {/* Escape in the editor hands Tab back to the browser: it must not close the drawer. */}
      <div onKeyDown={(e) => { if (e.key === "Escape" && (e.target as HTMLElement).tagName === "TEXTAREA") e.preventDefault(); }}>{children}</div>
    </Drawer>
  );
}
