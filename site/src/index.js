const EMAIL_RE = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;
const MAX_BODY = 2048;
const SECURITY_HEADERS = {
  "strict-transport-security": "max-age=31536000; includeSubDomains",
  "content-security-policy":
    "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'self' https://api.github.com; frame-ancestors 'none'; base-uri 'none'; form-action 'self'",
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

async function handleWaitlist(request, env) {
  if (request.method !== "POST") {
    return json({ error: "Use POST." }, 405);
  }
  if (!sameOrigin(request)) {
    return json({ error: "Same-origin JSON only." }, 403);
  }

  let body;
  try {
    body = await readBody(request);
  } catch (_error) {
    return json({ error: "Could not read that form." }, 400);
  }

  if (!body || typeof body !== "object" || Array.isArray(body)) {
    return json({ error: "Could not read that form." }, 400);
  }

  if (String(body.company || "").trim()) {
    return json({ ok: true });
  }

  const email = normalizeEmail(body.email);
  if (!EMAIL_RE.test(email) || email.length > 254) {
    return json({ error: "Enter a valid email." }, 400);
  }

  const ip = clientIp(request);
  if (!ip) {
    return json({ error: "Could not save that email." }, 400);
  }
  if (!(await takeRateSlot(env, `rate:${ip}`))) {
    return json({ error: "Wait a minute and try again." }, 429);
  }

  const emailKey = `email:${email}`;
  if (!(await env.WAITLIST.get(emailKey))) {
    await env.WAITLIST.put(
      emailKey,
      JSON.stringify({ email, created_at: new Date().toISOString() }),
    );
  }
  return json({ ok: true });
}

async function handleForget(request, env) {
  if (request.method !== "POST") {
    return json({ error: "Use POST." }, 405);
  }
  if (!sameOrigin(request)) {
    return json({ error: "Same-origin JSON only." }, 403);
  }

  let body;
  try {
    body = await readBody(request);
  } catch (_error) {
    return json({ error: "Could not read that form." }, 400);
  }

  if (!body || typeof body !== "object" || Array.isArray(body)) {
    return json({ error: "Could not read that form." }, 400);
  }

  if (String(body.company || "").trim()) {
    return json({ ok: true });
  }

  const email = normalizeEmail(body.email);
  if (!EMAIL_RE.test(email) || email.length > 254) {
    return json({ error: "Enter a valid email." }, 400);
  }

  const ip = clientIp(request);
  if (!ip) {
    return json({ error: "Could not remove that email." }, 400);
  }
  if (!(await takeRateSlot(env, `rate-forget:${ip}`))) {
    return json({ error: "Wait a minute and try again." }, 429);
  }

  await env.WAITLIST.delete(`email:${email}`);
  return json({ ok: true });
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
    return withSecurityHeaders(await env.ASSETS.fetch(request));
  },
};
