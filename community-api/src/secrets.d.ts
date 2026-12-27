// Set with "wrangler secret put". On a PC it works without: see canSignIn.
interface Env {
  /** To delete someone at WorkOS who deletes their account. */
  WORKOS_API_KEY?: string;
  /** What WorkOS signs its messages to /v1/auth/events with. */
  WORKOS_WEBHOOK_SECRET?: string;
}
