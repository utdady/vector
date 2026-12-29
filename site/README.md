# Vector website

Static site for Vector: what the app is, where to download it, and recent versions.

Release files stay on GitHub. This folder publishes the pages. The waitlist form posts JSON to `/api/waitlist` from this origin, which stores emails in the `WAITLIST` KV namespace. Removal posts JSON to `/api/waitlist/forget` and deletes that key. Anyone who knows an address can still remove it; outbound mail is not wired, so there is no confirmation token yet. HTTP requests redirect to HTTPS.

## Preview

```
npx wrangler dev
```

Run that from `site/`. The local server uses the same HTML routing as Cloudflare.

## Deploy

```
npx wrangler deploy
```

The first deploy publishes `vector` on the account’s `workers.dev` address: `https://vector.utdady.workers.dev`. A custom domain can be attached later.
