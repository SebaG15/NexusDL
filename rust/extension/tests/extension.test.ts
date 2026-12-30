import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { describe, it } from "node:test";
import {
  buildNativePayload,
  extractExtension,
  formatCookiesHeader,
  isDomainExcluded,
  isStreamMedia,
  isTrackableMedia,
  normalizeSettings,
  redactSensitiveHeaders,
  shouldCancelBrowserDownload,
  shouldInterceptDownload,
  TabMediaCache,
} from "../src/shared/filters.js";
import {
  DEFAULT_SETTINGS,
  type DetectedMedia,
  NATIVE_HOST_NAME,
} from "../src/shared/protocol.js";

describe("extension protocol & filters", () => {
  it("uses canonical native messaging host name", () => {
    assert.equal(NATIVE_HOST_NAME, "com.nexusdm.bridge");
  });

  it("extracts extensions cleanly from URLs with query strings", () => {
    assert.equal(extractExtension("https://example.com/archive.ZIP?token=abc#top"), "zip");
    assert.equal(extractExtension("https://example.com/video.m3u8?exp=999"), "m3u8");
    assert.equal(extractExtension("https://example.com/noext/"), null);
  });

  it("filters downloads by extension, toggle, bypass, excluded domain, and minimum size", () => {
    assert.equal(shouldInterceptDownload({ url: "https://example.com/file.zip" }), true);
    assert.equal(shouldInterceptDownload({ url: "https://example.com/page.html" }), false);
    assert.equal(shouldInterceptDownload({ url: "https://example.com/file.zip", bypassed: true }), false);
    assert.equal(shouldInterceptDownload({ url: "chrome://downloads/file.zip" }), false);

    assert.equal(
      shouldInterceptDownload(
        { url: "https://example.com/file.zip" },
        { ...DEFAULT_SETTINGS, interceptEnabled: false },
      ),
      false,
    );

    assert.equal(
      shouldInterceptDownload(
        { url: "https://sub.private.org/file.zip" },
        { ...DEFAULT_SETTINGS, excludedDomains: ["private.org"] },
      ),
      false,
    );

    assert.equal(
      shouldInterceptDownload(
        { url: "https://example.com/small.zip", fileSize: 1024 },
        { ...DEFAULT_SETTINGS, minFileSizeBytes: 1024 * 1024 },
      ),
      false,
    );

    assert.equal(
      shouldInterceptDownload(
        { url: "https://example.com/large.zip", fileSize: 5 * 1024 * 1024 },
        { ...DEFAULT_SETTINGS, minFileSizeBytes: 1024 * 1024 },
      ),
      true,
    );
  });

  it("matches excluded domains and subdomains strictly", () => {
    assert.equal(isDomainExcluded("https://cdn.example.com/a.zip", ["example.com"]), true);
    assert.equal(isDomainExcluded("https://example.com/a.zip", ["example.com"]), true);
    assert.equal(isDomainExcluded("https://notexample.com/a.zip", ["example.com"]), false);
  });

  it("detects HLS/DASH streams and media by URL extension and MIME type", () => {
    assert.equal(isStreamMedia("https://cdn.example.com/live/master.m3u8"), true);
    assert.equal(isStreamMedia("https://cdn.example.com/live/manifest.mpd"), true);
    assert.equal(isStreamMedia("https://cdn.example.com/stream", "application/vnd.apple.mpegurl"), true);
    assert.equal(isStreamMedia("https://cdn.example.com/stream", "application/dash+xml; charset=utf-8"), true);
    assert.equal(isStreamMedia("https://cdn.example.com/movie.mp4", "video/mp4"), false);

    assert.equal(isTrackableMedia("https://cdn.example.com/movie.mp4", "video/mp4"), true);
    assert.equal(isTrackableMedia("https://cdn.example.com/audio", "audio/mpeg"), true);
    assert.equal(isTrackableMedia("https://cdn.example.com/index.html", "text/html"), false);
  });

  it("builds exact NativeMessagingMessage schema payload", () => {
    const payload = buildNativePayload({
      url: "https://cdn.example.com/video/master.m3u8?token=xyz",
      referrer: "https://example.com/watch",
      cookies: formatCookiesHeader([{ name: "sid", value: "abc" }]),
      userAgent: "TestAgent/1.0",
      headers: { Referer: "https://example.com/watch" },
      tabUrl: "https://example.com/watch",
      tabTitle: "Sample Video",
    });

    assert.deepEqual(Object.keys(payload).sort(), [
      "cookies",
      "headers",
      "is_stream",
      "manifest_url",
      "referrer",
      "suggested_filename",
      "tab_title",
      "tab_url",
      "url",
      "user_agent",
    ]);
    assert.equal(payload.is_stream, true);
    assert.equal(payload.manifest_url, payload.url);
    assert.equal(payload.suggested_filename, "master.m3u8");
    assert.equal(payload.cookies, "sid=abc");
  });

  it("redacts Authorization and Cookie headers for safe logging", () => {
    const redacted = redactSensitiveHeaders({
      Authorization: "Bearer secret",
      Cookie: "sid=123",
      Referer: "https://example.com",
    });
    assert.equal(redacted.Authorization, "[REDACTED]");
    assert.equal(redacted.Cookie, "[REDACTED]");
    assert.equal(redacted.Referer, "https://example.com");
  });

  it("enforces fail-open rule: never cancel browser download unless native host accepts", () => {
    assert.equal(shouldCancelBrowserDownload(null), false);
    assert.equal(shouldCancelBrowserDownload(undefined), false);
    assert.equal(shouldCancelBrowserDownload({ error: "Core Daemon is not running" }), false);
    assert.equal(shouldCancelBrowserDownload({ ok: false }), false);
    assert.equal(shouldCancelBrowserDownload({ ok: true, error: "partial failure" }), false);
    assert.equal(shouldCancelBrowserDownload({ ok: true }), true);
    assert.equal(shouldCancelBrowserDownload({ queued: true }), true);
  });

  it("bounds media cache per tab and clears cleanly", () => {
    const cache = new TabMediaCache(3);
    const make = (i: number): DetectedMedia => ({
      url: `https://example.com/video-${i}.mp4`,
      mimeType: "video/mp4",
      isStream: false,
      manifestUrl: null,
      filename: `video-${i}.mp4`,
      tabId: 7,
      tabUrl: null,
      tabTitle: null,
      referrer: null,
      headers: {},
      sizeBytes: null,
      detectedAt: i,
    });

    cache.add(make(1));
    cache.add(make(2));
    cache.add(make(3));
    cache.add(make(4));

    const items = cache.get(7);
    assert.equal(items.length, 3);
    assert.equal(items[0].url, "https://example.com/video-4.mp4");

    cache.clear(7);
    assert.equal(cache.get(7).length, 0);
  });

  it("normalizes user settings safely", () => {
    const normalized = normalizeSettings({
      interceptEnabled: false,
      minFileSizeBytes: -50,
      interceptExtensions: [".ZIP", " mp4 ", ""],
      excludedDomains: [" Example.COM "],
    });
    assert.equal(normalized.interceptEnabled, false);
    assert.equal(normalized.floatingButtonEnabled, true);
    assert.equal(normalized.minFileSizeBytes, 0);
    assert.deepEqual(normalized.interceptExtensions, ["zip", "mp4"]);
    assert.deepEqual(normalized.excludedDomains, ["example.com"]);
  });
});

import {
  classifyNativeError,
  classifyNativeResponse,
} from "../src/shared/filters.js";

function extensionIdFromKey(key: string): string {
  const digest = createHash("sha256").update(Buffer.from(key, "base64")).digest();
  let id = "";
  for (const byte of digest.subarray(0, 16)) {
    id += String.fromCharCode(97 + (byte >> 4));
    id += String.fromCharCode(97 + (byte & 0x0f));
  }
  return id;
}

describe("manifest identity (Nexus Download Manager / nexusdm)", () => {
  const chromium = JSON.parse(readFileSync(path.join(process.cwd(), "manifest.chromium.json"), "utf8"));
  const firefox = JSON.parse(readFileSync(path.join(process.cwd(), "manifest.firefox.json"), "utf8"));

  it("uses the visible app name and nexusdm version", () => {
    assert.equal(chromium.name, "Nexus Download Manager");
    assert.equal(firefox.name, "Nexus Download Manager");
    assert.equal(chromium.manifest_version, 3);
    assert.equal(firefox.manifest_version, 3);
  });

  it("keeps a fixed RSA public key that derives a stable Chromium extension ID", () => {
    assert.equal(typeof chromium.key, "string");
    assert.ok(chromium.key.length > 100);
    const id = extensionIdFromKey(chromium.key);
    assert.match(id, /^[a-p]{32}$/);
    assert.equal(extensionIdFromKey(chromium.key), id);
  });

  it("uses the exact gecko id nexusdm@nexusdm.local", () => {
    assert.equal(firefox.browser_specific_settings.gecko.id, "nexusdm@nexusdm.local");
  });

  it("never commits a private key", () => {
    const entries = readdirSync(process.cwd(), { recursive: true, encoding: "utf8" });
    const forbidden = entries.filter((entry) => entry.endsWith(".pem") || entry.endsWith(".key"));
    assert.deepEqual(forbidden, []);
  });
});

describe("native host connection diagnosis", () => {
  it("classifies host missing, unauthorized ID and daemon down separately", () => {
    assert.equal(classifyNativeError(new Error("Specified native messaging host not found.")).state, "host_not_found");
    assert.equal(classifyNativeError(new Error("No such native application com.nexusdm.bridge")).state, "host_not_found");
    assert.equal(classifyNativeError(new Error("No such native application com.aria2dm.bridge")).state, "host_not_found");
    assert.equal(classifyNativeError(new Error("Access to the specified native messaging host is forbidden.")).state, "unauthorized");
    assert.equal(classifyNativeError(new Error("connect ECONNREFUSED")).state, "daemon_down");
    assert.match(classifyNativeError(new Error("Access to the specified native messaging host is forbidden.")).message, /ID no autorizado/);
    assert.match(classifyNativeError(new Error("Specified native messaging host not found.")).message, /Host no encontrado/);
  });

  it("classifies ping responses from the native host", () => {
    assert.equal(classifyNativeResponse({ ok: true, daemon_running: true }).state, "connected");
    assert.equal(classifyNativeResponse({ ok: false, daemon_running: false, code: "daemon_down", error: "Core Daemon is not running" }).state, "daemon_down");
    assert.equal(classifyNativeResponse(null).state, "daemon_down");
  });
});
