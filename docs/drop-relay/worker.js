// M138 T3 — Cloudflare Worker template for the self-hosted Drop relay.
//
// The same four verbs as the `braid-drop-relay` binary, over the Worker
// runtime's `Request`/`Response` API. Storage is the Worker KV namespace
// `DROP_UPLOADS` with a TTL (M138 A2: data auto-deletes within TTL). The
// HMAC verification mirrors `braid_drop_relay::OneTimeUploadToken`.
//
// Deploy with `wrangler deploy` after setting:
//   wrangler secret put UPLOAD_SECRET
//
// wrangler.toml:
//   name = "braid-drop-relay"
//   main = "worker.js"
//   compatibility_date = "2026-12-01"
//   [[kv_namespaces]]
//   binding = "DROP_UPLOADS"
//   id = "<your kv namespace id>"

const ENCODER = new TextEncoder();

// HMAC-SHA256 over `id|expires|read_key` (mirrors the Rust `sign`).
async function sign(secret, id, expires, readKey) {
  const key = await crypto.subtle.importKey(
    "raw",
    ENCODER.encode(secret),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const data = ENCODER.encode(`${id}|${expires}|${readKey}`);
  const sig = await crypto.subtle.sign("HMAC", key, data);
  return [...new Uint8Array(sig)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

function hex(bytes) {
  return [...bytes].map((b) => b.toString(16).padStart(2, "0")).join("");
}

async function verifyToken(secret, token, nowMs) {
  const parts = token.split(".");
  if (parts.length !== 4) return null;
  const [id, expiresStr, readKey, signature] = parts;
  if (!id || !expiresStr || !readKey || signature.length !== 64) return null;
  if (!/^[0-9a-f]+$/.test(id) || !/^[0-9]+$/.test(expiresStr)) return null;
  const expires = Number(expiresStr);
  const expected = await sign(secret, id, expires, readKey);
  // Constant-time-ish compare (Worker crypto.subtle timing is not guaranteed,
  // but the token is short-lived and the read key is bound in the signature).
  if (expected !== signature) return null;
  if (expires <= nowMs) return null;
  return { id, expires, readKey };
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const rest = url.pathname.startsWith("/u/") ? url.pathname.slice(3) : "";
    if (!rest) return new Response("not found\n", { status: 404 });
    const segments = rest.split("/");
    const nowMs = Date.now();
    const secret = env.UPLOAD_SECRET;

    if (request.method === "POST" && segments.length === 1) {
      const token = segments[0];
      const verified = await verifyToken(secret, token, nowMs);
      if (!verified) return new Response("unauthorized\n", { status: 401 });
      const body = await request.arrayBuffer();
      if (body.byteLength > Number(env.MAX_BYTES ?? 67108864)) {
        return new Response("payload too large\n", { status: 413 });
      }
      const name = request.headers.get("X-Drop-Name") || "drop.zip";
      const existing = await env.DROP_UPLOADS.get(verified.id);
      if (existing) return new Response("already uploaded\n", { status: 409 });
      const ttl = Math.ceil((verified.expires - nowMs) / 1000);
      await env.DROP_UPLOADS.put(verified.id, body, { expirationTtl: ttl, metadata: { readKey: verified.readKey, name } });
      return new Response(JSON.stringify({ id: verified.id, name, size: body.byteLength }), {
        status: 201,
        headers: { "Content-Type": "application/json" },
      });
    }

    if (request.method === "GET" && segments.length === 1) {
      const readKey = segments[0];
      const list = await env.DROP_UPLOADS.list();
      const entries = [];
      for (const k of list.keys) {
        const meta = k.metadata;
        if (meta && meta.readKey === readKey) {
          const v = await env.DROP_UPLOADS.get(k.name, { type: "arrayBuffer" });
          entries.push({ id: k.name, name: meta.name, size: v ? v.byteLength : 0 });
        }
      }
      entries.sort((a, b) => a.id.localeCompare(b.id));
      const etag = `"${await tag(entries)}"`;
      if (request.headers.get("If-None-Match") === etag) {
        return new Response(null, { status: 304, headers: { ETag: etag } });
      }
      return new Response(JSON.stringify(entries), {
        status: 200,
        headers: { "Content-Type": "application/json", ETag: etag },
      });
    }

    if (request.method === "GET" && segments.length === 2) {
      const [, id] = segments;
      const value = await env.DROP_UPLOADS.get(id, { type: "arrayBuffer" });
      if (!value) return new Response("not found\n", { status: 404 });
      await env.DROP_UPLOADS.delete(id); // M138 T2: deletion after fetch (one-time)
      return new Response(value, {
        status: 200,
        headers: { "Content-Type": "application/octet-stream" },
      });
    }

    if (request.method === "DELETE" && segments.length === 2) {
      const [, id] = segments;
      await env.DROP_UPLOADS.delete(id); // idempotent
      return new Response(null, { status: 204 });
    }

    return new Response("method not allowed\n", { status: 405 });
  },
};

async function tag(entries) {
  const data = ENCODER.encode(entries.map((e) => `${e.id}|${e.size};`).join(""));
  const digest = await crypto.subtle.digest("SHA-256", data);
  return hex(new Uint8Array(digest));
}
