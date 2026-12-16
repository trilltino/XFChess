# Tauri bridge HTTP matrix

Runtime Axum inventory, including mounted aliases and explicit methods. `ANY` denotes a nested service. Implicit HEAD fallback is not a separate registration. Reviewed evidence is separate from observed statuses; a 2xx alone does not prove behavior.

| Method | Matched path | Success test | Failure/authorization test |
|---|---|---|---|
| GET | `/api/auth/check-wallet/{pubkey}` | gap | gap |
| GET | `/api/auth/me` | gap | gap |
| GET | `/api/backend-url` | gap | gap |
| GET | `/api/consent` | gap | gap |
| GET | `/api/fresh-blockhash` | gap | gap |
| GET | `/api/needs-profile-step` | gap | gap |
| GET | `/pending` | gap | gap |
| GET | `/pending/stream` | gap | gap |
| GET | `/status` | gap | gap |
| GET | `/token` | gap | gap |
| GET | `/tournament-admin` | gap | gap |
| GET | `/tournament-admin/` | gap | gap |
| GET | `/tournament-admin/{*path}` | gap | gap |
| GET | `/wallet-ui` | gap | gap |
| GET | `/wallet-ui/` | gap | gap |
| GET | `/wallet-ui/{*path}` | gap | gap |
| PATCH | `/api/auth/username` | gap | gap |
| POST | `/api/auth/add-email` | gap | gap |
| POST | `/api/auth/broadcast-tx` | gap | gap |
| POST | `/api/auth/init-profile-tx` | gap | gap |
| POST | `/api/auth/link-wallet` | gap | gap |
| POST | `/api/auth/login` | gap | gap |
| POST | `/api/auth/login-email` | gap | gap |
| POST | `/api/auth/register` | gap | gap |
| POST | `/api/auth/register-email` | gap | gap |
| POST | `/api/auth/sync-profile` | gap | gap |
| POST | `/api/consent` | gap | gap |
| POST | `/api/debug-log` | gap | gap |
| POST | `/api/game/launch` | gap | gap |
| POST | `/api/open-email-step` | gap | gap |
| POST | `/api/open-profile-step` | gap | gap |
| POST | `/api/ready` | gap | gap |
| POST | `/api/set-backend-url` | gap | gap |
| POST | `/api/simulate-tx` | gap | gap |
| POST | `/api/wallet/open` | gap | gap |
| POST | `/cancel` | gap | gap |
| POST | `/close` | gap | gap |
| POST | `/hide` | gap | gap |
| POST | `/resolved` | gap | gap |
| POST | `/token` | gap | gap |
| POST | `/wallet` | gap | gap |
| POST | `/wallet/disconnect` | gap | gap |
