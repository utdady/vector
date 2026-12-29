const EMAIL_RE = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;
const MAX_BODY = 2048;
const SECURITY_HEADERS = {
  "strict-transport-security": "max-age=31536000; includeSubDomains",
  "content-security-policy":
    "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
  "x-content-type-options": "nosniff",
  "x-frame-options": "DENY",
  "referrer-policy": "no-referrer",
  "permissions-policy":
    "accelerometer=(), camera=(), geolocation=(), gyroscope=(), magnetometer=(), microphone=(), payment=(), usb=()",
};

function withSecurityHeaders(response) {
  const headers = new Headers(response.headers);
  for (const [name, value] of Object.entries(SECURITY_HEADERS)) {
    headers.set(name, value);
  }
  return new Response(response.body, {
    status: response.status,
    statusText: response.statusText,
    headers,
  });
}

function json(data, status = 200) {
  return withSecurityHeaders(
    new Response(JSON.stringify(data), {
      status,
      headers: {
        "content-type": "application/json; charset=utf-8",
        "cache-control": "no-store",
      },
    }),
  );
}

function normalizeEmail(value) {
  return String(value || "")
    .trim()
    .toLowerCase();
}

function sameOrigin(request) {
  const expected = new URL(request.url).origin;
  const origin = request.headers.get("Origin");
  if (origin !== expected) return false;
  const site = request.headers.get("Sec-Fetch-Site");
  if (site && site !== "same-origin") return false;
  return true;
}

function clientIp(request) {
  const ip = (request.headers.get("cf-connecting-ip") || "").trim();
  return ip || null;
}

async function readBody(request) {
  const type = request.headers.get("content-type") || "";
  const media = type.split(";", 1)[0].trim().toLowerCase();
  if (media !== "application/json") {
    throw new Error("json only");
  }
  const declared = request.headers.get("content-length");
  if (declared && Number(declared) > MAX_BODY) throw new Error("too large");
  if (!request.body) return {};
  const reader = request.body.getReader();
  const chunks = [];
  let size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    size += value.byteLength;
    if (size > MAX_BODY) {
      try {
        await reader.cancel();
      } catch (_error) {
        // Best-effort cancel after the cap is already exceeded.
      }
      throw new Error("too large");
    }
    chunks.push(value);
  }
  const bytes = new Uint8Array(size);
  let offset = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, offset);
    offset += chunk.byteLength;
  }
  const text = new TextDecoder().decode(bytes);
  return JSON.parse(text || "{}");
}

async function takeRateSlot(env, key) {
  const recent = await env.WAITLIST.get(key);
  if (recent) return false;
  await env.WAITLIST.put(key, "1", { expirationTtl: 60 });
  return true;
}

async function readEmailForm(request, missingIp) {
  if (request.method !== "POST") {
    return { error: json({ error: "Use POST." }, 405) };
  }
  if (!sameOrigin(request)) {
    return { error: json({ error: "Same-origin JSON only." }, 403) };
  }

  let body;
  try {
    body = await readBody(request);
  } catch (error) {
    if (error && error.message === "too large") {
      return { error: json({ error: "That form is too large." }, 413) };
    }
    return { error: json({ error: "Could not read that form." }, 400) };
  }

  if (!body || typeof body !== "object" || Array.isArray(body)) {
    return { error: json({ error: "Could not read that form." }, 400) };
  }

  if (String(body.company || "").trim()) {
    return { honeypot: true };
  }

  const email = normalizeEmail(body.email);
  if (!EMAIL_RE.test(email) || email.length > 254) {
    return { error: json({ error: "Enter a valid email." }, 400) };
  }

  const ip = clientIp(request);
  if (!ip) {
    return { error: json({ error: missingIp }, 400) };
  }
  return { email, ip };
}

async function handleWaitlist(request, env) {
  const parsed = await readEmailForm(request, "Could not save that email.");
  if (parsed.error) return parsed.error;
  if (parsed.honeypot) return json({ ok: true });
  if (!(await takeRateSlot(env, `rate:${parsed.ip}`))) {
    return json({ error: "Wait a minute and try again." }, 429);
  }

  const emailKey = `email:${parsed.email}`;
  if (!(await env.WAITLIST.get(emailKey))) {
    await env.WAITLIST.put(
      emailKey,
      JSON.stringify({ email: parsed.email, created_at: new Date().toISOString() }),
    );
  }
  return json({ ok: true });
}

async function handleForget(request, env) {
  const parsed = await readEmailForm(request, "Could not remove that email.");
  if (parsed.error) return parsed.error;
  if (parsed.honeypot) return json({ ok: true });
  if (!(await takeRateSlot(env, `rate-forget:${parsed.ip}`))) {
    return json({ error: "Wait a minute and try again." }, 429);
  }

  await env.WAITLIST.delete(`email:${parsed.email}`);
  return json({ ok: true });
}

const GITHUB_HEADERS = {
  Accept: "application/vnd.github+json",
  "User-Agent": "vector-site",
};

async function cachedGithub(cacheKey, upstream) {
  const cache = caches.default;
  const key = new Request(cacheKey);
  const hit = await cache.match(key);
  if (hit) return withSecurityHeaders(hit);
  let response;
  try {
    response = await fetch(upstream, { headers: GITHUB_HEADERS });
  } catch (_error) {
    return json({ error: "releases unavailable" }, 502);
  }
  if (!response.ok) {
    return json({ error: "releases unavailable" }, 502);
  }
  const body = await response.text();
  const cached = new Response(body, {
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "public, max-age=300",
    },
  });
  await cache.put(key, cached.clone());
  return withSecurityHeaders(cached);
}

async function handleReleases(request, latest) {
  if (request.method !== "GET" && request.method !== "HEAD") {
    return json({ error: "Use GET." }, 405);
  }
  if (latest) {
    return cachedGithub(
      "https://vector.utdady.workers.dev/api/releases/latest",
      "https://api.github.com/repos/utdady/vector/releases/latest",
    );
  }
  return cachedGithub(
    "https://vector.utdady.workers.dev/api/releases",
    "https://api.github.com/repos/utdady/vector/releases?per_page=20",
  );
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const local = url.hostname === "localhost" || url.hostname === "127.0.0.1";
    if (url.protocol === "http:" && !local) {
      url.protocol = "https:";
      return withSecurityHeaders(Response.redirect(url.toString(), 301));
    }
    if (url.pathname === "/api/waitlist") {
      return handleWaitlist(request, env);
    }
    if (url.pathname === "/api/waitlist/forget") {
      return handleForget(request, env);
    }
    if (url.pathname === "/api/releases/latest") {
      return handleReleases(request, true);
    }
    if (url.pathname === "/api/releases") {
      return handleReleases(request, false);
    }
    return withSecurityHeaders(await env.ASSETS.fetch(request));
  },
};
