export const roles = ["Judge", "Planner", "Executor", "Specialist"];
export const labels = ["裁判", "决策", "执行", "会诊"];
export const defaults = ["API", "Gemini", "Codex", "Claude"];
export type Channel = {
  name: string;
  kind: string;
  url: string;
  model: string;
  price: number;
  input_price?: number;
  output_price?: number;
  cached_input_price?: number;
  reasoning_price?: number;
};
export type Snapshot = {
  auto_strategy: string;
  aliases: { name: string; chain: string[]; strategy: string }[];
  samples: {
    id: number;
    keyid: string;
    expires: number;
    prompt: string;
    truncated: boolean;
  }[];
  health: Record<
    string,
    { state: string; ttft_ms: number | null; seconds: number }
  >;
  channels: Channel[];
  roles: { role: string; chain: string[] }[];
  keys: {
    id: string;
    consumer: string;
    models: string[];
    rpm: number;
    daily: number;
    remaining: number;
    expires: number;
  }[];
  threads: {
    title?: string;
    thread: string;
    state: string;
    isolated: boolean;
    hops: number;
    max_hops: number;
    started: number;
    updated: number;
    cost: number;
  }[];
  leases: { writer: string; thread: string }[];
  ledger: {
    channel: string;
    status: number;
    ttft: number;
    ms: number;
    request_id?: string;
    billing?: { tokens: number[]; costs: number[] };
    cost: number;
    hops: number;
    usage: unknown;
    consumer?: string;
    tpot: number;
    attempts?: { name: string; ms: number; status: number }[];
  }[];
  binary: string;
  workspace: string;
};
export type EventRow = {
  role: string;
  kind: string;
  text: string;
  seq: number;
};
export type Probe = { name: string; ok: boolean; path?: string };
export const empty: Snapshot = {
  health: {},
  channels: [],
  roles: [],
  keys: [],
  threads: [],
  leases: [],
  ledger: [],
  auto_strategy: "priority",
  aliases: [],
  samples: [],
  binary: "",
  workspace: "",
};
let token = "";
export function authenticate(value: string) {
  token = value;
}
export function headers(): Record<string, string> {
  return {
    "x-libraport": "console",
    ...(token ? { Authorization: "Bearer " + token } : {}),
  };
}
export async function api<T = unknown>(
  op: string,
  data: unknown = {},
): Promise<T> {
  const r = await fetch("/api/admin/" + op, {
    method: "POST",
    headers: { "content-type": "application/json", ...headers() },
    body: JSON.stringify(data),
  });
  if (r.status === 403) window.dispatchEvent(new Event("auth-required"));
  if (!r.ok) throw Error(op);
  return r.json();
}
