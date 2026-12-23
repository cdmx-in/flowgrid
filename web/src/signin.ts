// How a user signs in, from what the session says of them. Pure, for the account page.
// The session user says `password` and `sso_provider`; a value that is absent is read as "a password".

export interface SignIn { password?: boolean; sso_provider?: string | null }

/** Whether the user has a password to change. `false` is sent only to a single sign-on user. */
export const hasPassword = (me: SignIn): boolean => me.password !== false;

/**
 * "Password", "Single sign-on (Okta)", or both. A user the server says has no password
 * (`password: false`) signs in through single sign-on, named or not. The provider's name is
 * shown as text.
 */
export function signInLabel(me: SignIn): string {
  const provider = typeof me.sso_provider === "string" ? me.sso_provider : "";
  const sso = provider ? `Single sign-on (${provider})` : "Single sign-on";
  if (me.password === false) return sso;
  if (!provider) return "Password";
  return me.password === true ? `Password, and ${sso}` : sso;
}
