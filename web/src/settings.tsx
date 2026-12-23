// The password form that the account page (account.tsx) shows.
import { useState } from "react";
import { api } from "./api";
import { Alert, fields, useAction } from "./ui";

/** Change your own password. The account page shows it to users who have one. */
export function PasswordForm({ onChanged }: { onChanged?: () => void }) {
  const action = useAction();
  const [done, setDone] = useState(false);
  return (
    <form className="panel narrow" onSubmit={(e) => {
      const element = e.currentTarget;
      const { revoke_tokens, ...form } = fields(e);
      setDone(false);
      action.run(async () => { await api("/password", { ...form, revoke_tokens: revoke_tokens === "on" }); element.reset(); setDone(true); onChanged?.(); });
    }}>
      <Alert>{action.error}</Alert>
      {done && <p className="notice" role="status">Password changed. Your other sessions are signed out.</p>}
      <label>Current password<input name="current" type="password" required autoComplete="current-password" /></label>
      <label>New password<input name="new" type="password" required minLength={12} maxLength={256} autoComplete="new-password" />
        <small>12 characters or more.</small></label>
      <label className="check"><input name="revoke_tokens" type="checkbox" defaultChecked />Also revoke my API tokens</label>
      <button type="submit" className="primary" disabled={action.busy}>Change password</button>
    </form>
  );
}
