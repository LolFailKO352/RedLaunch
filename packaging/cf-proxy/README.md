# RedLaunch CurseForge Proxy (Zero-Config for End Users)

CurseForge Core API requires an API key (`x-api-key`) from [CurseForge for Studios](https://console.curseforge.com/).
Keeping that key inside this tiny Cloudflare Worker lets **every RedLaunch user** browse and install CurseForge mods/modpacks with **zero setup**, while never embedding your key in the desktop binary.

## Option A — Recommended: Cloudflare Worker Proxy (free tier, key stays secret)

1. Get a free API key at <https://console.curseforge.com/>.
2. Deploy this worker:
   ```bash
   cd packaging/cf-proxy
   npx wrangler login
   npx wrangler secret put CF_API_KEY
   npx wrangler deploy
   ```
3. Save the deployed worker URL (e.g. `https://redlaunch-cf-proxy.<subdomain>.workers.dev`) in GitHub repository secrets:
   ```bash
   gh secret set REDLAUNCH_CF_PROXY_URL --repo LolFailKO352/RedLaunch
   ```
4. Tag a new release (e.g. `v0.1.4`) — GitHub Actions bakes `REDLAUNCH_CF_PROXY_URL` into all Windows, Linux, and macOS builds automatically.

## Option B — Direct GitHub Secret (simpler, key baked into release binary)

```bash
gh secret set REDLAUNCH_CF_API_KEY --repo LolFailKO352/RedLaunch
```
*(Note: CurseForge recommends keeping API keys server-side via a proxy for open-source projects, so Option A is preferred.)*
