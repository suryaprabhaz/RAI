# ChatGPT account mode

RAI supports the official **Sign in with ChatGPT** open-source flow. This is
not a reuse of ChatGPT web cookies and does not call private `chatgpt.com`
endpoints.

## How it works

1. Choose `ChatGPT account` as the RAI provider.
2. Select **Continue with ChatGPT** in Settings.
3. RAI opens OpenAI authorization in the system browser.
4. RAI receives the loopback callback on `127.0.0.1` and validates state,
   PKCE, nonce, issuer, audience, expiry, and the OpenAI JWKS signature.
5. RAI stores the account tokens in Windows Credential Manager.
6. Chat messages use the OpenAI Responses API with `store: false` and the
   account's ChatGPT-plan permission.

No OpenAI API key is required. The user must approve the requested scopes, and
usage remains subject to the user's ChatGPT plan limits.

## Security

- Access and refresh tokens never enter the SQLite database, frontend storage,
  URLs, logs, or chat transcripts.
- RAI uses a stable opaque host id and fresh state/nonce/PKCE values for each
  authorization attempt.
- Disconnect revokes the renewable session and deletes the local keyring entry.
- RAI does not access the user's ChatGPT conversations or private account data.

The direct dynamic-registration flow is intended for open-source clients. A
closed-source commercial distribution requires the applicable OpenAI partner
approval/client configuration before publishing.
