// A self-contained copy of the API v1 types so this starter builds without publishing the SDK.
// If you use @live-recorder/plugin-sdk in your own project, you can import these types from it.

export type PluginErrorCode =
  | "UNSUPPORTED"
  | "NOT_LIVE"
  | "NEEDS_LOGIN"
  | "GEO_BLOCKED"
  | "UPSTREAM"
  | "PLUGIN_ERROR"
  | "PLUGIN_RESULT";

export interface FetchInit {
  method?: string;
  headers?: Record<string, string>;
  body?: string;
}

export interface FetchHeaders {
  get(name: string): string | null;
  has(name: string): boolean;
  forEach(callback: (value: string, key: string) => void): void;
}

export interface FetchResponse {
  ok: boolean;
  status: number;
  statusText: string;
  url: string;
  headers: FetchHeaders;
  text(): string;
  json<T = unknown>(): T;
}

export interface PluginContext {
  fetch(url: string, init?: FetchInit): FetchResponse;
  crypto: {
    md5(input: string): string;
    sha1(input: string): string;
    sha256(input: string): string;
    hmacSha256(input: string, key: string): string;
    hex(input: string): string;
    base64Encode(input: string): string;
    base64Decode(input: string): string;
  };
  log(...args: unknown[]): void;
  fail(code: PluginErrorCode | string, message: string): never;
}

export interface SegmentDecryptPair {
  psch: string;
  pkey: string;
  keystream?: string;
}

export interface SegmentDecryptSpec {
  scheme: "mouflon-v2";
  pairs: SegmentDecryptPair[];
}

export interface StreamQuality {
  id: string;
  label: string;
  url: string;
  protocol?: "hls" | "flv" | "auto";
  headers?: Record<string, string>;
  segmentDecrypt?: SegmentDecryptSpec;
  /** True for finite-length media (e.g. a replay); the app finalizes on EOF. */
  finite?: boolean;
}

export interface StreamInfo {
  title: string;
  author?: string;
  avatarUrl?: string;
  live?: boolean;
  /** Optional reason shown when live is false. */
  message?: string;
  qualities: StreamQuality[];
  defaultQualityId?: string;
}

export interface PluginDefinition {
  match?(url: string): boolean;
  resolve(
    ctx: PluginContext,
    input: { url: string },
  ): StreamInfo | Promise<StreamInfo>;
}

export function definePlugin<T extends PluginDefinition>(plugin: T): T {
  return plugin;
}
