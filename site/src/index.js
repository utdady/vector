const EMAIL_RE = /^[^\s@]+@[^\s@]+\.[^\s@]+$/;
const MAX_BODY = 2048;

function json(data, status = 200) {
  return new Response(JSON.stringify(data), {
    status,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "no-store",
    },
  });
}

function normalizeEmail(value) {
  return String(value || "")
    .trim()
    .toLowerCase();
}

async function readBody(request) {
  const type = request.headers.get("content-type") || "";
  const text = await request.text();
  if (text.length > MAX_BODY) throw new Error("too large");
  if (type.includes("application/json")) {
    return JSON.parse(text || "{}");
  }
  const params = new URLSearchParams(text);
  return {
    email: params.get("email") || "",
    company: params.get("company") || "",
  };
}

async function handleWaitlist(request, env) {
  if (request.method !== "POST") {
    return json({ error: "Use POST." }, 405);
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

  const ip = request.headers.get("cf-connecting-ip") || "unknown";
  const rateKey = `rate:${ip}`;
  const recent = await env.WAITLIST.get(rateKey);
  if (recent) {
    return json({ error: "Wait a minute and try again." }, 429);
  }

  const emailKey = `email:${email}`;
  if (!(await env.WAITLIST.get(emailKey))) {
    await env.WAITLIST.put(
      emailKey,
      JSON.stringify({ email, created_at: new Date().toISOString() }),
    );
  }
  await env.WAITLIST.put(rateKey, "1", { expirationTtl: 60 });
  return json({ ok: true });
}

async function handleForget(request, env) {
  if (request.method !== "POST") {
    return json({ error: "Use POST." }, 405);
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

  const ip = request.headers.get("cf-connecting-ip") || "unknown";
  const rateKey = `rate-forget:${ip}`;
  const recent = await env.WAITLIST.get(rateKey);
  if (recent) {
    return json({ error: "Wait a minute and try again." }, 429);
  }

  await env.WAITLIST.delete(`email:${email}`);
  await env.WAITLIST.put(rateKey, "1", { expirationTtl: 60 });
  return json({ ok: true });
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (url.pathname === "/api/waitlist") {
      return handleWaitlist(request, env);
    }
    if (url.pathname === "/api/waitlist/forget") {
      return handleForget(request, env);
    }
    return env.ASSETS.fetch(request);
  },
};
