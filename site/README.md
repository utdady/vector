# Vector website

Static site for Vector: what the app is, where to download it, and recent versions.

Release files stay on GitHub. This folder publishes the pages. The waitlist form posts to `/api/waitlist`, which stores emails in the `WAITLIST` KV namespace. Removal posts to `/api/waitlist/forget` and deletes that key.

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
