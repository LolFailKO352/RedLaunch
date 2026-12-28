// RedLaunch CurseForge Core API Proxy (Cloudflare Worker)
// Keeps CF_API_KEY strictly server-side so end users never configure any keys.

const CF_API_ORIGIN = "https://api.curseforge.com";

const ALLOWED_GET_PATTERNS = [
  /^\/v1\/mods\/search$/,
  /^\/v1\/mods\/\d+$/,
  /^\/v1\/mods\/\d+\/files$/,
  /^\/v1\/mods\/\d+\/files\/\d+\/download-url$/,
  /^\/v1\/games\/432(\/.*)?$/,
];

const ALLOWED_POST_PATHS = new Set(["/v1/mods/files"]);

export default {
  async fetch(request, env) {
    if (request.method === "OPTIONS") {
      return new Response(null, {
        status: 204,
        headers: corsHeaders(),
      });
    }

    if (!env.CF_API_KEY) {
      return jsonResponse(
        { error: "CF_API_KEY secret is not configured on this worker." },
        500
      );
    }

    const url = new URL(request.url);
    const path = url.pathname;

    const isAllowedGet =
      request.method === "GET" && ALLOWED_GET_PATTERNS.some((re) => re.test(path));
    const isAllowedPost =
      request.method === "POST" && ALLOWED_POST_PATHS.has(path);

    if (!isAllowedGet && !isAllowedPost) {
      return jsonResponse({ error: "Endpoint not allowed." }, 403);
    }

    const targetUrl = `${CF_API_ORIGIN}${path}${url.search}`;
    const headers = new Headers({
      "x-api-key": env.CF_API_KEY,
      "User-Agent": "RedLaunch-CF-Proxy/1.0",
      Accept: "application/json",
    });

    if (isAllowedPost) {
      headers.set("Content-Type", "application/json");
    }

    const upstream = await fetch(targetUrl, {
      method: request.method,
      headers,
      body: isAllowedPost ? await request.text() : undefined,
      cf: isAllowedGet ? { cacheTtl: 180, cacheEverything: true } : undefined,
    });

    const respHeaders = new Headers(corsHeaders());
    respHeaders.set(
      "Content-Type",
      upstream.headers.get("Content-Type") || "application/json"
    );
    if (isAllowedGet && upstream.ok) {
      respHeaders.set("Cache-Control", "public, max-age=180");
    }

    return new Response(upstream.body, {
      status: upstream.status,
      headers: respHeaders,
    });
  },
};

function corsHeaders() {
  return {
    "Access-Control-Allow-Origin": "*",
    "Access-Control-Allow-Methods": "GET, POST, OPTIONS",
    "Access-Control-Allow-Headers": "Content-Type",
  };
}

function jsonResponse(body, status) {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      ...corsHeaders(),
      "Content-Type": "application/json",
    },
  });
}
