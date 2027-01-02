/**
 * Live Recorder Plugin SDK v1
 *
 * A plugin is a single bundled ESM file exporting `definePlugin({ match?, resolve })`.
 * The app executes it in a QuickJS sandbox. Plugins cannot access the filesystem, spawn
 * processes, read environment variables, or use timers/subscriptions that outlive resolve().
 *
 * Globals available at runtime include standard ECMAScript built-ins plus a reduced
 * `URL` / `URLSearchParams` shim. There is no DOM and no `setTimeout`.
 */

export type PluginErrorCode =
  | "UNSUPPORTED"
  | "NOT_LIVE"
  | "NEEDS_LOGIN"
  | "GEO_BLOCKED"
  | "UPSTREAM"
  | "PLUGIN_ERROR"
  | "PLUGIN_RESULT";

export interface FetchInit {
  method?: "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS" | string;
  /** Only User-Agent, Referer, Origin and normal API headers are supported. Cookie is managed by the host. */
  headers?: Record<string, string>;
  /** String request body. JSON.stringify objects yourself. */
  body?: string;
}

export interface FetchHeaders {
  get(name: string): string | null;
  has(name: string): boolean;
  forEach(callback: (value: string, key: string) => void): void;
}

/**
 * A synchronous, cookie-aware fetch. `await ctx.fetch(...)` also works because awaiting a
 * non-Promise value is legal JavaScript, but no network work happens after resolve returns.
 * Requests are restricted to the hostnames approved for this plugin, and redirects are
 * re-validated against the same allowlist.
 */
export interface FetchResponse {
  ok: boolean;
  status: number;
  statusText: string;
  url: string;
  headers: FetchHeaders;
  text(): string;
  json<T = unknown>(): T;
}

export interface PluginCrypto {
  md5(input: string): string;
  sha1(input: string): string;
  sha256(input: string): string;
  hmacSha256(input: string, key: string): string;
  hex(input: string): string;
  base64Encode(input: string): string;
  base64Decode(input: string): string;
}

export interface PluginContext {
  fetch(url: string, init?: FetchInit): FetchResponse;
  crypto: PluginCrypto;
  /** Logs are shown in the app's plugin diagnostics (max 200 lines). Do not log secrets. */
  log(...args: unknown[]): void;
  /** Throw a user-presentable plugin error with a stable error code. */
  fail(code: PluginErrorCode | string, message: string): never;
}

export interface ResolveInput {
  /** The exact URL entered by the user. */
  url: string;
}

export type StreamProtocol = "hls" | "flv" | "auto";

export interface SegmentDecryptPair {
  /** Mouflon protection scheme identifier advertised in the master playlist. */
  psch: string;
  /** Key identifier declared in the master playlist. */
  pkey: string;
  /**
   * Hex-encoded XOR keystream (at least 16 bytes) for this pkey, obtained and derived by the
   * plugin itself (e.g. from the Mouflon sync endpoint). Optional: when omitted the recorder
   * fails with MOULFON_KEY_MISSING instead of consulting a built-in key store.
   */
  keystream?: string;
}

export interface SegmentDecryptSpec {
  /** URL-token decryption supported by the app's HLS playlist rewriter. */
  scheme: "mouflon-v2";
  /** Pairs in master-playlist declaration order; the app picks the first one with a keystream. */
  pairs: SegmentDecryptPair[];
}

export interface StreamQuality {
  /** Stable identifier chosen by the plugin, e.g. "1080p". */
  id: string;
  /** User-facing label, e.g. "1080P 原画". */
  label: string;
  /** Direct media URL. Must be http(s) and on one of the approved network hosts. */
  url: string;
  /** Optional input hint; the recorder auto-detects when omitted. */
  protocol?: StreamProtocol;
  /**
   * Only User-Agent, Referer and Origin are accepted. Do not put Cookie here: cookies are
   * available to ctx.fetch during resolve, but are not forwarded to the media downloader.
   */
  headers?: Record<string, string>;
  /**
   * Present when the media playlist is returned without protection query parameters and
   * the app must rewrite the playlist for the recorder. The plugin supplies the key material
   * (`keystream`) for the pkey it selects; the app never sends this field to the frontend.
   */
  segmentDecrypt?: SegmentDecryptSpec;
  /**
   * True when this quality is a finite-length file (e.g. a replay / catch-up recording)
   * instead of a live stream. When ffmpeg reaches the end of the file the app finalizes the
   * recording immediately instead of waiting for the stream to resume, and it never
   * re-downloads the whole file after a partial capture. Defaults to false.
   */
  finite?: boolean;
}

export interface StreamInfo {
  title: string;
  author?: string;
  avatarUrl?: string;
  /**
   * Defaults to true. Return false (or call ctx.fail("NOT_LIVE", ...)) when offline.
   * When false, the watchlist still uses `title` / `author` / `avatarUrl` / `message`
   * to show the host cover and status.
   */
  live?: boolean;
  /** Optional reason shown when `live` is false (e.g. "主播当前未开播"). */
  message?: string;
  qualities: StreamQuality[];
  defaultQualityId?: string;
}

export interface PluginDefinition {
  /** Optional secondary check after the manifest's `match` URL globs already matched. */
  match?(url: string): boolean;
  /**
   * Resolve a page URL into direct stream qualities. Must complete within 15 seconds.
   * Async functions are accepted as long as they resolve without timers or external callbacks.
   */
  resolve(ctx: PluginContext, input: ResolveInput): StreamInfo | Promise<StreamInfo>;
}

/** Identity helper that gives editors full type inference for a plugin definition. */
export function definePlugin<T extends PluginDefinition>(plugin: T): T {
  return plugin;
}
