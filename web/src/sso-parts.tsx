// Single sign-on, the small parts other pages use: the buttons on the sign-in page, and a user's
// linked sign-ins. The settings page for providers is in sso.tsx.
import { useState } from "react";
import { api, type User } from "./api";
import { ConfirmDialog } from "./dialog";
import { Alert, fields, useAction, useData } from "./ui";
import { type Button, type Identities, type Kind, type Linked, startUrl } from "./sso";
import { Time } from "./timeview";
import "./sso.css";

/** Google's "G", drawn here: nothing is loaded from another host. */
function GoogleMark() {
  return (
    <svg viewBox="0 0 48 48" aria-hidden="true">
      <path fill="#EA4335" d="M24 9.5c3.54 0 6.71 1.22 9.21 3.6l6.85-6.85C35.9 2.38 30.47 0 24 0 14.62 0 6.51 5.38 2.56 13.22l7.98 6.19C12.43 13.72 17.74 9.5 24 9.5z" />
      <path fill="#4285F4" d="M46.98 24.55c0-1.57-.15-3.09-.38-4.55H24v9.02h12.94c-.58 2.96-2.26 5.48-4.78 7.18l7.73 6c4.51-4.18 7.09-10.36 7.09-17.65z" />
      <path fill="#FBBC05" d="M10.53 28.59c-.48-1.45-.76-2.99-.76-4.59s.27-3.14.76-4.59l-7.98-6.19C.92 16.46 0 20.12 0 24c0 3.88.92 7.54 2.56 10.78l7.97-6.19z" />
      <path fill="#34A853" d="M24 48c6.48 0 11.93-2.13 15.89-5.81l-7.73-6c-2.15 1.45-4.92 2.3-8.16 2.3-6.26 0-11.57-4.22-13.47-9.91l-7.98 6.19C6.51 42.62 14.62 48 24 48z" />
    </svg>
  );
}

/** Any other provider: a key. */
function KeyMark() {
  return (
    <svg viewBox="0 0 24 24" aria-hidden="true" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
      <circle cx="8" cy="15" r="4" /><path d="M11 12l9-9M16 7l3 3M14 9l2 2" />
    </svg>
  );
}

export const Mark = ({ kind }: { kind: Kind }) => (kind === "google" ? <GoogleMark /> : <KeyMark />);

/** One button for each enabled provider, then a line that says "or". Real links, so they work
 *  from the keyboard and without a script. */
export function SignInButtons({ providers, next }: { providers: Button[]; next: string }) {
  if (providers.length === 0) return null;
  return (
    <>
      <ul className="sso-list" aria-label="Single sign-on">
        {providers.map((p) => (
          <li key={p.id}>
            <a className="sso-button" href={startUrl(p.id, next)}><Mark kind={p.kind} /><span>Continue with {p.name}</span></a>
          </li>
        ))}
      </ul>
      <p className="or" role="separator"><span>or</span></p>
    </>
  );
}

export const useIdentities = () => useData<Identities>("/sso/identities");

/** On a user's card: the sign-ins linked to them, and the address a provider may link by. */
export function SignIns({ user, sso }: { user: User; sso: ReturnType<typeof useIdentities> }) {
  const action = useAction();
  const [saved, setSaved] = useState(false);
  const [unlinking, setUnlinking] = useState<Linked>();
  const { data, reload } = sso;
  const mine = data?.identities.filter((i) => i.user_id === user.id) ?? [];
  if (!data || (data.providers === 0 && mine.length === 0)) return null;
  const person = data.users.find((u) => u.id === user.id);
  return (
    <section className="sso-signins" aria-label={`Sign-ins of ${user.username}`}>
      <h3>Single sign-on</h3>
      <Alert>{action.error}</Alert>
      {!person?.password && <p className="muted">No password: this account signs in through a provider.</p>}
      {mine.length === 0 ? <p className="muted">Not linked to any provider.</p> : (
        <ul className="plain">
          {mine.map((i) => (
            <li key={i.id} className="inline">
              <span className="grow wrap"><strong>{i.provider}</strong> <span className="muted">{i.email || "no verified email"} · last signed in <Time at={i.last_login_at} relative /></span></span>
              <button type="button" className="danger" disabled={action.busy} onClick={() => { action.reset(); setUnlinking(i); }}>Unlink</button>
            </li>
          ))}
        </ul>
      )}
      <ConfirmDialog open={!!unlinking} onClose={() => setUnlinking(undefined)} title={`Unlink ${unlinking?.provider ?? ""}?`} tone="danger" confirm="Unlink" busy={action.busy} error={action.error}
        onConfirm={() => action.run(async () => { await api(`/sso/identities/${unlinking!.id}/unlink`, {}); setUnlinking(undefined); await reload(); })}>
        <p>Their sessions through it end at once.</p>
      </ConfirmDialog>
      <form className="inline" onSubmit={(e) => {
        const { email } = fields(e);
        setSaved(false);
        action.run(async () => { await api(`/sso/users/${user.id}/email`, { email }); await reload(); setSaved(true); });
      }}>
        <input name="email" type="email" maxLength={254} defaultValue={person?.email ?? ""} key={person?.email ?? ""}
          aria-label={`Email of ${user.username}, for linking`} placeholder="Email, to link a first sign-in" autoComplete="off" />
        <button type="submit" disabled={action.busy}>Save email</button>
        {saved && <span className="muted" role="status">Saved.</span>}
      </form>
    </section>
  );
}
