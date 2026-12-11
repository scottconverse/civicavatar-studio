import { vi } from "vitest";

export interface MockCall {
  url: string;
  method: string;
  body: string | null;
}

type Handler = (init?: RequestInit) => Response | Promise<Response>;

/**
 * Replace global.fetch with a router keyed by "METHOD /url" (or just "/url"
 * for any method). Returns the recorded calls and the mock function.
 */
export function mockFetch(routes: Record<string, Handler>) {
  const calls: MockCall[] = [];
  const fn = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = typeof input === "string" ? input : input.toString();
    const method = (init?.method ?? "GET").toUpperCase();
    calls.push({ url, method, body: typeof init?.body === "string" ? init.body : null });
    const handler =
      routes[`${method} ${url}`] ?? routes[url] ?? routes[`GET ${url}`];
    if (handler === undefined) {
      throw new Error(`No fetch mock for ${method} ${url}`);
    }
    return handler(init);
  });
  global.fetch = fn as unknown as typeof fetch;
  return { calls, fn };
}

export function json(data: unknown, status = 200): Response {
  return new Response(JSON.stringify(data), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}
