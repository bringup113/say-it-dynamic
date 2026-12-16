import { readFileSync } from "node:fs";
import crypto from "node:crypto";

export const UPDATER_FORMAT_VERSION = 1;
export const UPDATER_KEY_ID = "bringup113-say-it-dynamic-v1";
export const UPDATER_PUBLIC_KEY_BASE64 = readFileSync(new URL("../src-tauri/updater-public-key.txt", import.meta.url), "utf8").trim();
export const GITHUB_REPO = "bringup113/say-it-dynamic";
export const MANIFEST_TAG = "update-manifest";
export const MANIFEST_FILENAME = "update.json";
export const STABLE_ALIAS_FILENAMES = Object.freeze({
  "windows-x86_64": "SayIt-x64-setup.exe",
  "macos-aarch64": "SayIt-arm64.dmg",
});

const SEMVER_RE = /^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?$/;

export function parseSemver(version) {
  const match = SEMVER_RE.exec(String(version ?? "").trim());
  if (!match) {
    throw new Error(`非法版本号：${version}`);
  }
  const prerelease = match[4]
    ? match[4].split(".").map((part) => (/^\d+$/.test(part) ? Number(part) : part))
    : [];
  return {
    major: Number(match[1]),
    minor: Number(match[2]),
    patch: Number(match[3]),
    prerelease,
  };
}

export function isPrerelease(version) {
  return parseSemver(version).prerelease.length > 0;
}

export function shouldAdvanceStableLatest(version, currentStableVersion = null) {
  if (isPrerelease(version)) return false;
  if (!currentStableVersion) return true;
  try {
    return compareSemver(version, currentStableVersion) >= 0;
  } catch {
    return true;
  }
}

export function compareSemver(left, right) {
  const a = parseSemver(left);
  const b = parseSemver(right);
  for (const key of ["major", "minor", "patch"]) {
    if (a[key] !== b[key]) return a[key] < b[key] ? -1 : 1;
  }
  const aPre = a.prerelease;
  const bPre = b.prerelease;
  if (aPre.length === 0 && bPre.length === 0) return 0;
  if (aPre.length === 0) return 1;
  if (bPre.length === 0) return -1;
  const len = Math.max(aPre.length, bPre.length);
  for (let i = 0; i < len; i += 1) {
    if (i >= aPre.length) return -1;
    if (i >= bPre.length) return 1;
    const x = aPre[i];
    const y = bPre[i];
    if (x === y) continue;
    const xNum = typeof x === "number";
    const yNum = typeof y === "number";
    if (xNum && yNum) return x < y ? -1 : 1;
    if (xNum !== yNum) return xNum ? -1 : 1;
    return x < y ? -1 : 1;
  }
  return 0;
}

export function buildAssetUrls({ tag, filename }) {
  return [`https://github.com/${GITHUB_REPO}/releases/download/${encodeURIComponent(tag)}/${encodeURIComponent(filename)}`];
}

export function mergeReleaseIntoManifest(previousPayload, releaseEntry, generatedAt = new Date().toISOString()) {
  const prevChannels = previousPayload?.channels && typeof previousPayload.channels === "object"
    ? previousPayload.channels
    : {};
  const nextChannels = {
    stable: prevChannels.stable ?? null,
    beta: prevChannels.beta ?? null,
  };

  if (releaseEntry.prerelease) {
    nextChannels.beta = releaseEntry;
  } else {
    if (!nextChannels.stable || compareSemver(releaseEntry.version, nextChannels.stable.version) >= 0) {
      nextChannels.stable = releaseEntry;
    }
    if (!nextChannels.beta || compareSemver(releaseEntry.version, nextChannels.beta.version) >= 0) {
      nextChannels.beta = releaseEntry;
    }
  }

  return {
    formatVersion: UPDATER_FORMAT_VERSION,
    generatedAt,
    channels: nextChannels,
  };
}

export function signManifestPayload(payloadObject, privateKeyPem, keyId = UPDATER_KEY_ID) {
  const payload = JSON.stringify(payloadObject);
  const signature = crypto
    .sign(null, Buffer.from(payload, "utf8"), crypto.createPrivateKey(privateKeyPem))
    .toString("base64");
  return {
    formatVersion: UPDATER_FORMAT_VERSION,
    keyId,
    payload,
    signature,
  };
}

export function verifySignedManifest(envelope, publicKeyBase64 = UPDATER_PUBLIC_KEY_BASE64, expectedKeyId = UPDATER_KEY_ID) {
  if (!envelope || typeof envelope !== "object") {
    throw new Error("更新清单格式无效");
  }
  if (envelope.formatVersion !== UPDATER_FORMAT_VERSION) {
    throw new Error(`不支持的更新清单格式版本：${envelope.formatVersion}`);
  }
  if (envelope.keyId !== expectedKeyId) {
    throw new Error(`不受信任的更新清单签名密钥：${envelope.keyId}`);
  }
  if (typeof envelope.payload !== "string" || typeof envelope.signature !== "string") {
    throw new Error("更新清单缺少正文或签名");
  }
  const spkiPrefix = Buffer.from("302a300506032b6570032100", "hex");
  const rawPub = Buffer.from(publicKeyBase64, "base64");
  if (rawPub.length !== 32) {
    throw new Error("Ed25519 公钥长度无效");
  }
  const publicKey = crypto.createPublicKey({
    key: Buffer.concat([spkiPrefix, rawPub]),
    format: "der",
    type: "spki",
  });
  const ok = crypto.verify(
    null,
    Buffer.from(envelope.payload, "utf8"),
    publicKey,
    Buffer.from(envelope.signature, "base64"),
  );
  if (!ok) {
    throw new Error("更新清单签名验证失败");
  }
  const parsed = JSON.parse(envelope.payload);
  if (!parsed || typeof parsed !== "object" || parsed.formatVersion !== UPDATER_FORMAT_VERSION) {
    throw new Error(`不支持的更新清单正文版本：${parsed?.formatVersion}`);
  }
  return parsed;
}
