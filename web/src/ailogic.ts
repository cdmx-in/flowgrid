// What the AI assistant's page holds and sends. The server refuses a field it does not know, so the
// form is built field by field from what it showed, never spread from it.
export interface Saved {
  enabled: boolean; base_url: string; allow_plain_http: boolean; key_set: boolean; model: string;
  updated_at?: number | null;
}

export const formOf = (saved: Saved) => ({
  enabled: saved.enabled, base_url: saved.base_url, allow_plain_http: saved.allow_plain_http, model: saved.model,
  key: "", remove_key: false,
});
