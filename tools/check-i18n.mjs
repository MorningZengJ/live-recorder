#!/usr/bin/env node
// Guards the i18n migration:
// 1. No Chinese characters may remain in frontend source outside locale catalogs and tests.
// 2. English and Simplified Chinese catalogs must contain the same key set (plural suffixes ignored).

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const srcDir = path.join(root, "src");
const localesDir = path.join(srcDir, "locales");

const HAN = /\p{Script=Han}/u;
const SKIP_DIRS = new Set(["locales", "i18n"]);
const PLURAL_SUFFIX = /_(zero|one|two|few|many|other)$/;

/** @returns {string[]} */
function walk(dir, out = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (dir === srcDir && SKIP_DIRS.has(entry.name)) continue;
      walk(full, out);
    } else if (/\.(ts|tsx)$/.test(entry.name) && !/\.test\.(ts|tsx)$/.test(entry.name)) {
      out.push(full);
    }
  }
  return out;
}

const violations = [];
for (const file of walk(srcDir)) {
  const lines = fs.readFileSync(file, "utf8").split(/\r?\n/);
  lines.forEach((line, index) => {
    if (HAN.test(line)) {
      violations.push(`${path.relative(root, file)}:${index + 1}: ${line.trim()}`);
    }
  });
}

function flatten(value, prefix = "", out = new Set()) {
  if (value && typeof value === "object" && !Array.isArray(value)) {
    for (const [key, child] of Object.entries(value)) {
      const next = prefix ? `${prefix}.${key}` : key;
      if (child && typeof child === "object" && !Array.isArray(child)) {
        flatten(child, next, out);
      } else {
        out.add(next.replace(PLURAL_SUFFIX, ""));
      }
    }
  }
  return out;
}

const keyIssues = [];
const enDir = path.join(localesDir, "en");
const zhDir = path.join(localesDir, "zh-CN");
for (const name of fs.readdirSync(enDir).filter((n) => n.endsWith(".json"))) {
  const enPath = path.join(enDir, name);
  const zhPath = path.join(zhDir, name);
  if (!fs.existsSync(zhPath)) {
    keyIssues.push(`zh-CN/${name}: file is missing`);
    continue;
  }
  const enKeys = flatten(JSON.parse(fs.readFileSync(enPath, "utf8")));
  const zhKeys = flatten(JSON.parse(fs.readFileSync(zhPath, "utf8")));
  for (const key of enKeys) {
    if (!zhKeys.has(key)) keyIssues.push(`zh-CN/${name}: missing key "${key}"`);
  }
  for (const key of zhKeys) {
    if (!enKeys.has(key)) keyIssues.push(`en/${name}: missing key "${key}"`);
  }
}

if (violations.length > 0) {
  console.error("Untranslated Chinese text found in frontend source:");
  for (const line of violations) console.error(`  ${line}`);
}
if (keyIssues.length > 0) {
  console.error("Locale catalog key mismatch:");
  for (const issue of keyIssues) console.error(`  ${issue}`);
}

if (violations.length > 0 || keyIssues.length > 0) {
  process.exit(1);
}

console.log("i18n check passed: no hardcoded Chinese and catalogs are in sync.");
